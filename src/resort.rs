//! Celestial Resort's story: Oshiro at his desk, in his halls and among his
//! clutter, his breakdown, the suite, the chase over the roof and its end; and
//! Theo in the vents, the guestbook, the memo and the diary. The things that
//! only this story moves are here too: clutter and its switches and cabinets,
//! the ghostly doors, and the doors and trapdoors that swing by themselves.
//!
//! [`Resort`] is all of this for one room. Make a new one with
//! [`Resort::load`] whenever a room loads, after its `World` is made and before
//! `Entities::load`, because spikes and springs hold on to its solids. Do what
//! [`Resort::take_actions`] returns before the room shows, since that sets the
//! room's light and music. Run [`Resort::before_player`] and [`Resort::update`]
//! on either side of the player's turn, even during Oshiro's slow motion.
//!
//! The level applies each half's actions immediately. A script gives the live
//! player commands in [`State::Dummy`]. The player still moves and collides.
//! The level also asks each tick:
//!
//! - [`Resort::skipping`]: while true, nothing else in the level moves.
//! - [`Resort::time_rate`]: how fast everything but this story runs. Angry
//!   Oshiro slows time down as he flies at the player.
//! - [`Resort::in_cutscene`]: the pause menu offers a skip, not a retry.
//! - [`Resort::can_talk`]: a press of Talk must not also dash.
//!
//! Pass on what other modules find: the events of the map's triggers to
//! [`Resort::begin`], [`Resort::start_oshiro`] and [`Resort::stop_oshiro`], and
//! the solids that the player dashes into to [`Resort::dashed_into`].
//!
//! While the view slides to the next room, call [`Resort::update_transition`]
//! on the new room instead of [`Resort::update`]. Theo crawls from vent to vent
//! across rooms: hand him on with [`Resort::take_theo`] and
//! [`Resort::bring_theo`].
//!
//! Clutter, doors and Oshiro's ghost are in the B-Side and C-Side as well, so
//! load this for their rooms too.
//!
//! As in the Prologue, `async` functions that [`resume`] steps once a tick
//! stand in for the original's coroutines, so that each takes as many frames.

use std::cell::{Cell, RefCell, RefMut};
use std::f32::consts::{PI, TAU};
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use crate::motion::Tour;
use crate::atlas::Atlas;
use crate::dialog::{
    self, Color, Host, Language, Layout, Metrics, Portrait, SaveField, Text, Textbox,
};
use crate::entities::Effect;
use crate::maps::{self, Decal, Entity, Point, Room};
use crate::player::{DashCollision, Facing, Player, State, Vec2, vec2};
use crate::prologue::{Portraits, Zoom};
use crate::runtime::{Routine, DELTA, calc};
use crate::save::{AreaMode, SaveData};
use crate::solids::{Axis, PlatformId, Rect, World};
use crate::traversal::{Object, Traversal};
use crate::triggers::{Event, Prompt};

/// The map entities that this module stands for. Of the `npc`s it takes those
/// whose name starts with `oshiro_03_` or `theo_03_`, and of `colorSwitch` all
/// but Farewell's `Lightning` one.
pub const HANDLED: [&str; 13] = [
    "npc",
    "redBlocks",
    "greenBlocks",
    "yellowBlocks",
    "colorSwitch",
    "clutterDoor",
    "clutterCabinet",
    "oshirodoor",
    "resortmirror",
    "resortRoofEnding",
    "friendlyGhost",
    "door",
    "trapdoor",
];

/// Opacity of the dark in the chapter's rooms, before `lighting_alpha_add`.
pub const BASE_LIGHTING: f32 = 0.15;

const LOBBY_FLAG: &str = "oshiro_resort_talked_1";
const HALLWAY_FLAG: &str = "oshiro_resort_talked_2";
const HALLWAY_2_FLAG: &str = "oshiro_resort_talked_3";
const CLUTTER_FLAGS: [&str; 3] = ["oshiro_clutter_0", "oshiro_clutter_1", "oshiro_clutter_2"];
const OPTIONAL_FLAGS: [&str; 3] = [
    "oshiro_clutter_optional_0",
    "oshiro_clutter_optional_1",
    "oshiro_clutter_optional_2",
];
/// In the order of [`Clutter`].
const CLEARED_FLAGS: [&str; 3] = [
    "oshiro_clutter_cleared_0",
    "oshiro_clutter_cleared_1",
    "oshiro_clutter_cleared_2",
];
const DOOR_OPEN_FLAG: &str = "oshiro_clutter_door_open";
const FINISHED_FLAG: &str = "oshiro_clutter_finished";
const BREAKDOWN_FLAG: &str = "oshiro_breakdown";
const SUITE_FLAG: &str = "oshiro_resort_suite";
const ROOF_FLAG: &str = "oshiro_resort_roof";
/// The original asks for this flag, but nothing ever sets it.
const ENDING_FLAG: &str = "oshiroEnding";
const THEO_FLAG: &str = "resort_theo";
const VENTS_APPEARED_FLAG: &str = "theoVentsAppeared";
const VENTS_TALKED_FLAG: &str = "theoVentsTalked";
const MEMO_FLAG: &str = "memo_read";
const SAD_COUNTER: &str = "oshiroSuiteSadConversation";
const MET_THEO: &str = "MetTheo";
const THEO_KNOWS_NAME: &str = "TheoKnowsName";

/// The first room of the roof, where the chase starts.
const ROOF_ROOM: &str = "roof00";

const WALK_SPEED: f32 = 64.0;
const RUN_SPEED: f32 = 90.0;
/// The view, in the room's pixels.
const VIEW: (f32, f32) = (320.0, 180.0);

// ---------------------------------------------------------------------------
// What goes in and out
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Line {
    FrontDesk,
    Guestbook,
    HallwayA,
    HallwayB,
    MemoOpening,
    Clutter0,
    Clutter1,
    Clutter2,
    Clutter0B,
    Clutter1B,
    Clutter2B,
    ClutterEnding,
    TheoNeverMet,
    TheoUnnamed,
    TheoIntro,
    TheoVents,
    Breakdown,
    Diary,
    Suite,
    Sad0,
    Sad1,
    Sad2,
    Sad3,
    Sad4,
    Sad5,
    Sad6,
    StartChase,
    ChaseEnd,
    Ending,
}

/// Dialog keys, in the order of [`Line`].
const LINES: [&str; 29] = [
    "CH3_OSHIRO_FRONT_DESK",
    "CH3_GUESTBOOK",
    "CH3_OSHIRO_HALLWAY_A",
    "CH3_OSHIRO_HALLWAY_B",
    "CH3_MEMO_OPENING",
    "CH3_OSHIRO_CLUTTER0",
    "CH3_OSHIRO_CLUTTER1",
    "CH3_OSHIRO_CLUTTER2",
    "CH3_OSHIRO_CLUTTER0_B",
    "CH3_OSHIRO_CLUTTER1_B",
    "CH3_OSHIRO_CLUTTER2_B",
    "CH3_OSHIRO_CLUTTER_ENDING",
    "CH3_THEO_NEVER_MET",
    "CH3_THEO_NEVER_INTRODUCED",
    "CH3_THEO_INTRO",
    "CH3_THEO_VENTS",
    "CH3_OSHIRO_BREAKDOWN",
    "CH3_DIARY",
    "CH3_OSHIRO_SUITE",
    "CH3_OSHIRO_SUITE_SAD0",
    "CH3_OSHIRO_SUITE_SAD1",
    "CH3_OSHIRO_SUITE_SAD2",
    "CH3_OSHIRO_SUITE_SAD3",
    "CH3_OSHIRO_SUITE_SAD4",
    "CH3_OSHIRO_SUITE_SAD5",
    "CH3_OSHIRO_SUITE_SAD6",
    "CH3_OSHIRO_START_CHASE",
    "CH3_OSHIRO_CHASE_END",
    "CH3_ENDING",
];

/// The chapter's words in the player's language, laid out once.
pub struct Texts {
    lines: Vec<Text>,
    memo: Text,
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
            memo: parse("CH3_MEMO", Memo::LINE_WIDTH, None, 1.0, Color::rgb(0, 0, 0))?,
        })
    }

    /// The memo, to draw on its page at 0.6 of full opacity and at
    /// [`Texts::memo_scale`] of its size. Its top is 210 pixels below the
    /// page's, and its middle is the page's.
    pub fn memo(&self) -> &Text {
        &self.memo
    }

    /// Some languages have words too long for a line, so they shrink.
    pub fn memo_scale(&self) -> f32 {
        let width = self.memo.widest_line() as f32 * Memo::TEXT_SCALE;
        Memo::TEXT_SCALE * (Memo::TEXT_WIDTH / width).min(1.0)
    }
}

/// The sizes of the clutter's images, in whole tiles.
#[derive(Clone)]
pub struct ClutterArt {
    /// For each colour, for each frame of its image: columns and rows.
    sizes: [Vec<(i32, i32)>; 3],
}

impl ClutterArt {
    /// `gameplay` is the atlas with the game's sprites.
    pub fn new(gameplay: &Atlas) -> ClutterArt {
        ClutterArt {
            sizes: Clutter::ALL.map(|color| {
                gameplay
                    .frames(color.image())
                    .map(|sprite| (sprite.width as i32 / 8, sprite.height as i32 / 8))
                    .collect()
            }),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Input {
    /// Confirm or cancel went down this tick. Either turns the textbox's pages.
    pub confirm: bool,
    pub cancel: bool,
    /// The menu's up or down went down this tick, for the memo.
    pub up: bool,
    pub down: bool,
    /// Talk went down this tick.
    pub talk: bool,
    pub pico8_unlocked: bool,
    /// Top left of the view at the start of the turn.
    pub camera: Point,
    /// How far the map's triggers shift the camera from the player.
    pub camera_offset: Point,
    /// Seconds that the level has run, across rooms, counting this tick.
    pub clock: f32,
    /// Opacity of the dark right now.
    pub lighting: f32,
}

/// A sound that something later stops. One of each plays. Stop them all when
/// the room goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Voice {
    Pico8,
    LobbyIntro,
    Pacing,
    Switch,
    Precharge,
    Charge,
    Slam,
}

/// The original's particle types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Particle {
    /// `NPC03_Oshiro_Lobby.P_AppearSpark`
    Spark,
    /// `BadelineOldsite.P_Vanish`
    Vanish,
    /// `DreamMirror.P_Shatter`
    Shatter,
    /// `DustStaticSpinner.P_Move`, behind everything.
    DustMove,
    /// `ParticleTypes.VentDust`, in front of everything.
    VentDust,
    /// `ClutterSwitch.P_Pressed`
    SwitchPressed,
    /// `ClutterSwitch.P_ClutterFly`, in front of everything.
    ClutterFly,
    /// `Dust.Burst`
    Dust,
}

/// Something for the level to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Sounds, screen shake, freezes, moved solids and deaths, as for entities.
    Effect(Effect),
    StartDummy,
    EndDummy,
    FacePlayer(Facing),
    WalkPlayer {
        facing: Facing,
        speed: f32,
    },
    EndWalk,
    EndExactWalk(Option<i32>),
    /// An explicit clip suspends motion selection until the scene clears it.
    PlayerAnimation(Option<&'static str>),
    Gravity(bool),
    SetSpeed(Vec2),
    PlacePlayer((i32, i32)),
    SnapCamera,
    /// `Player::bounce`, off Oshiro's head.
    Bounce {
        from_y: f32,
    },
    /// Put the view's top left corner here.
    MoveCamera(Point),
    StartSound {
        voice: Voice,
        event: &'static str,
        at: Point,
    },
    /// Harmless if it has ended.
    StopSound(Voice),
    /// Cut every sound in `bus:/gameplay_sfx`.
    StopGameplaySounds,
    /// Theo takes a step. It sounds as the player's would on the ground there.
    Footstep(Point),
    /// Change the music, or stop it, without telling the session.
    PlayMusic(Option<&'static str>),
    /// Give the session this music, or none, and play what the session says.
    /// Changing the event drops its parameters. Then set `progress`, if any.
    SetMusic {
        event: Option<&'static str>,
        progress: Option<i32>,
    },
    /// Raise the session's music progress by one: `Music::step_progress`.
    StepMusic,
    /// Set the session's `layer1`, `layer2` and so on.
    SetMusicLayer {
        layer: i32,
        value: f32,
    },
    /// Set the opacity of the dark.
    SetLighting(f32),
    /// Set the session's `lighting_alpha_add`. It counts from the next room.
    SetLightingAdd(f32),
    /// Set or clear this session flag.
    SetFlag(&'static str, bool),
    SetCounter(&'static str, i32),
    /// Set the save file's own flag: `SaveData::set_flag`.
    SetSaveFlag(&'static str),
    /// Move the respawn point without marking a checkpoint or banking dashes.
    SetRespawn(Point),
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
    /// Throw a chip of this tileset.
    Debris {
        at: Point,
        tile: char,
    },
    /// Leave a red afterimage of angry Oshiro: 0.6 opaque, for half a second.
    Trail,
    /// Collect the berries that follow the player and call
    /// `SaveData::complete_area`. The chapter goes on for now.
    CompleteArea,
    /// The screen is black. Save, and show the chapter's end.
    LeaveChapter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cutscene {
    Lobby,
    Guestbook,
    Hallway,
    Hallway2,
    Memo,
    /// Oshiro asks for a clean-up, or at last is done with it.
    Clutter,
    /// A second talk with him in between.
    ClutterTalk,
    TheoEscape,
    TheoVents,
    Breakdown,
    Diary,
    Suite,
    SuiteTalk,
    Rooftop,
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
    let (x, y) = (to.x - from.x, to.y - from.y);
    let distance = x.hypot(y);
    if distance <= step {
        to
    } else {
        point(from.x + x / distance * step, from.y + y / distance * step)
    }
}

const fn point(x: f32, y: f32) -> Point {
    Point { x, y }
}

fn shifted(at: Point, x: f32, y: f32) -> Point {
    point(at.x + x, at.y + y)
}

fn distance(from: Point, to: Point) -> f32 {
    (to.x - from.x).hypot(to.y - from.y)
}

/// The direction from one point to another, in radians.
fn angle(from: Point, to: Point) -> f32 {
    (to.y - from.y).atan2(to.x - from.x)
}

fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    from + (to - from) * amount
}

fn lerp_point(from: Point, to: Point, amount: f32) -> Point {
    point(lerp(from.x, to.x, amount), lerp(from.y, to.y, amount))
}

/// How far `value` is on the way between the two, from 0 to 1.
fn part(value: f32, from: f32, to: f32) -> f32 {
    ((value - from) / (to - from)).clamp(0.0, 1.0)
}

/// A curve from `from` to `to` that `control` pulls to its side.
fn curve(from: Point, to: Point, control: Point, amount: f32) -> Point {
    let start = lerp_point(from, control, amount);
    let end = lerp_point(control, to, amount);
    lerp_point(start, end, amount)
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

/// Everything left to chance, which the original draws from generators seeded
/// by the clock. A fixed seed keeps replays exact. This is xorshift.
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

    /// A whole number below `end`.
    fn below(&mut self, end: usize) -> usize {
        (self.next() * end as f32) as usize
    }

    fn side(&mut self) -> f32 {
        [1.0, -1.0][self.below(2)]
    }

    fn shake(&mut self) -> Point {
        let mut offset = || self.below(3) as f32 - 1.0;
        point(offset(), offset())
    }

    fn shuffle<T>(&mut self, items: &mut [T]) {
        for last in (1..items.len()).rev() {
            items.swap(last, self.below(last + 1));
        }
    }
}

/// A sway that starts at 1 and dies down.
#[derive(Clone, Copy)]
struct Wiggle {
    seconds: f32,
    frequency: f32,
    time: Option<f32>,
}

impl Wiggle {
    const fn new(seconds: f32, frequency: f32) -> Wiggle {
        Wiggle {
            seconds,
            frequency,
            time: None,
        }
    }

    fn start(&mut self) {
        self.time = Some(0.0);
    }

    fn update(&mut self, delta: f32) {
        self.time = self
            .time
            .map(|time| time + delta)
            .filter(|time| *time < self.seconds);
    }

    fn value(&self) -> f32 {
        self.time.map_or(0.0, |time| {
            (TAU * self.frequency * time).cos() * (1.0 - time / self.seconds)
        })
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
    ($($name:ident: $path:literal, $delay:literal, $frames:expr $(, $next:ident)?;)*) => {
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
    OSHIRO_IDLE: "characters/oshiro/oshiro", 0.08, run::<11>(31), OSHIRO_IDLE;
    OSHIRO_SIDE: "characters/oshiro/oshiro", 0.1, run::<7>(87), OSHIRO_SIDE;
    OSHIRO_MOVE: "characters/oshiro/oshiro", 0.06, run::<11>(42), OSHIRO_MOVE;
    OSHIRO_APPEAR: "characters/oshiro/oshiro", 0.08, run::<31>(0), OSHIRO_IDLE;
    OSHIRO_FALL: "characters/oshiro/oshiro", 0.07, run::<9>(73), OSHIRO_ON_GROUND;
    OSHIRO_RECOVER: "characters/oshiro/oshiro", 0.08, run::<8>(94), OSHIRO_IDLE;
    OSHIRO_ON_GROUND: "characters/oshiro/oshiro", 0.09, run::<5>(82), OSHIRO_ON_GROUND;

    BOSS_TRANSFORM: "characters/oshiro/oshiro", 0.07, run::<5>(53), BOSS_BREW;
    BOSS_BREW: "characters/oshiro/oshiro", 0.07, run::<3>(58), BOSS_BREW;
    BOSS_BURST: "characters/oshiro/oshiro", 0.07, run::<12>(61), BOSS_IDLE;
    BOSS_CALM_DOWN: "characters/oshiro/boss", 0.06, [
        38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 53, 53, 53, 53, 53, 54, 55,
        56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67,
    ];
    BOSS_RESPAWN: "characters/oshiro/boss", 0.06, run::<13>(0), BOSS_IDLE;
    BOSS_IDLE: "characters/oshiro/boss", 0.09, run::<8>(13), BOSS_IDLE;
    BOSS_CHARGE: "characters/oshiro/boss", 0.08, run::<13>(21), BOSS_DASH;
    BOSS_DASH: "characters/oshiro/boss", 0.06, run::<4>(34), BOSS_DASH;
    BOSS_HURT: "characters/oshiro/boss", 0.04, run::<5>(68);
    LIGHTNING: "characters/oshiro/lightning", 0.03, run::<7>(0);

    THEO_IDLE: "characters/theo/theo", 0.1, run::<10>(0), THEO_IDLE;
    THEO_WALK: "characters/theo/theo", 0.1, run::<10>(50), THEO_WALK;
    THEO_DUCK: "characters/theo/theo", 0.1, run::<8>(60), THEO_CRAWL;
    THEO_CRAWL: "characters/theo/theo", 0.1, run::<7>(68), THEO_CRAWL;
    THEO_GO_TO_VENT: "characters/theo/theo", 0.1, run::<5>(101), THEO_PULL_VENT;
    THEO_PULL_VENT: "characters/theo/theo", 0.1, run::<4>(106), THEO_PULL_VENT;
    THEO_FALL_VENT: "characters/theo/theo", 0.1, [
        109, 109, 109, 109, 109, 109, 109, 109, 110, 111, 112, 113, 114, 114, 115, 116, 117, 118,
        119, 120, 121, 122, 123,
    ], THEO_IDLE;

    WOOD_DOOR_IDLE: "objects/door/door", 0.1, [0], WOOD_DOOR_IDLE;
    WOOD_DOOR_OPEN: "objects/door/door", 0.05, [4, 2, 1], WOOD_DOOR_CLOSE;
    WOOD_DOOR_CLOSE: "objects/door/door", 0.05, [1, 1, 1, 1, 1, 2, 3, 4], WOOD_DOOR_IDLE;
    METAL_DOOR_IDLE: "objects/door/metaldoor", 0.1, [0], METAL_DOOR_IDLE;
    METAL_DOOR_OPEN: "objects/door/metaldoor", 0.05, [4, 2, 1], METAL_DOOR_CLOSE;
    METAL_DOOR_CLOSE: "objects/door/metaldoor", 0.05, [1, 1, 1, 1, 1, 2, 3, 4], METAL_DOOR_IDLE;
    GHOST_DOOR_IDLE: "objects/door/ghost_door", 0.06, run::<20>(0), GHOST_DOOR_IDLE;
    GHOST_DOOR_OPEN: "objects/door/ghost_door", 0.06, run::<9>(20);
    TRAPDOOR_IDLE: "objects/door/trap", 0.1, [0], TRAPDOOR_IDLE;
    TRAPDOOR_OPEN: "objects/door/trap", 0.05, [0, 1, 2, 3, 3, 4, 5, 6, 7];
    TRAPDOOR_LIFT: "objects/door/trap", 0.05, run::<5>(0);
    // The original plays the one above backwards, and so starts it at its
    // first frame, which then ends it.
    TRAPDOOR_DROP: "objects/door/trap", 0.05, [0];

    GLASS_BREAK: "objects/mirror/glassbreak", 0.08, run::<9>(0), GLASS_BROKEN;
    GLASS_BROKEN: "objects/mirror/glassbreak", 0.08, [9], GLASS_BROKEN;

    SWITCH_IDLE: "objects/resortclutter/clutter_button", 0.09, run::<8>(0), SWITCH_IDLE;
    SWITCH_BREAK: "objects/resortclutter/clutter_button", 0.08, run::<11>(8), SWITCH_ACTIVE;
    SWITCH_ACTIVE: "objects/resortclutter/clutter_button", 0.09, run::<9>(19), SWITCH_ACTIVE;
    CABINET_IDLE: "objects/resortclutter/cabinet", 0.09, [0], CABINET_IDLE;
    CABINET_OPEN: "objects/resortclutter/cabinet", 0.08, run::<3>(0), CABINET_OPENED;
    CABINET_OPENED: "objects/resortclutter/cabinet", 0.09, run::<6>(2), CABINET_OPENED;
    CABINET_CLOSE: "objects/resortclutter/cabinet", 0.08, run::<8>(8), CABINET_IDLE;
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

    fn plays(&self, clip: &'static Clip) -> bool {
        std::ptr::eq(self.clip, clip) && !self.done
    }

    /// Goes on if the clip already plays.
    fn play(&mut self, clip: &'static Clip) {
        if !self.plays(clip) {
            *self = Animation::new(clip);
        }
    }

    /// Returns whether it goes to another frame.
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

    fn image(&self) -> Image {
        (self.clip.path, self.clip.frames[self.frame])
    }
}

/// An image of the gameplay atlas: its prefix and frame, for `Atlas::frame`.
pub type Image = (&'static str, usize);

// ---------------------------------------------------------------------------
// The player
// ---------------------------------------------------------------------------

/// Which way to look for a place to stand.
#[derive(Clone, Copy)]
enum Way {
    /// Down to the ground.
    Down,
    /// Up out of the ground.
    Up,
}

/// The player as the scripts see them, whoever moves them.
#[derive(Clone, Copy)]
struct Body {
    x: f32,
    y: f32,
    hitbox: Rect,
    /// What Oshiro can touch.
    hurtbox: Rect,
    facing: Facing,
    speed: Vec2,
    on_ground: bool,
    /// They stood on the ground before this tick's move.
    stood: bool,
    wall_left: bool,
    wall_right: bool,
    /// Free to walk, jump and talk.
    in_control: bool,
    climbing: bool,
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
}

/// Whether a point is in the room or at most `edge` pixels outside it, and
/// `below` pixels at the bottom.
fn is_within(at: Point, room: maps::Rect, edge: i32, below: i32) -> bool {
    at.x > (room.x - edge) as f32
        && at.y > (room.y - edge) as f32
        && at.x < (room.x + room.width + edge) as f32
        && at.y < (room.y + room.height + below) as f32
}

fn center(rect: Rect) -> Point {
    point(
        rect.x as f32 + rect.width as f32 / 2.0,
        rect.y as f32 + rect.height as f32 / 2.0,
    )
}

/// The pixels that a box touches, `x` and `y` being its top left corner.
fn pixels(x: f32, y: f32, width: f32, height: f32) -> Rect {
    let (left, top) = (x.floor(), y.floor());
    let (right, bottom) = ((x + width).ceil(), (y + height).ceil());
    Rect::new(
        left as i32,
        top as i32,
        (right - left) as i32,
        (bottom - top) as i32,
    )
}

// ---------------------------------------------------------------------------
// People
// ---------------------------------------------------------------------------

/// Oshiro as he usually is. For the one who chases, see [`Boss`].
#[derive(Clone)]
pub struct Oshiro {
    /// The middle of his feet.
    pub position: Point,
    pub visible: bool,
    /// Negative widths mirror him: he then faces left.
    pub scale: Point,
    /// How far to draw him below `position`.
    pub bob: f32,
    /// Opacity of the light that he gives off.
    pub light: f32,
    /// Where that light is. In the lobby he has only the [`Limelight`].
    pub glow: Option<Glow>,
    animation: Animation,
    wiggle: Wiggle,
    /// Turns to the side when his portrait does.
    expressive: bool,
    /// Vanishes outside the room.
    shy: bool,
    /// Turned into the boss, so his image has another middle.
    changed: bool,
    /// He moves after the rest: from the tick after he changed, because he
    /// then stands before them.
    moves_last: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glow {
    /// Pixels above his feet.
    pub above: f32,
    /// The radii between which it fades.
    pub fades: (f32, f32),
}

impl Oshiro {
    /// Pixels per second, for walks.
    const SPEED: f32 = 80.0;

    fn new(position: Point, side: f32) -> Oshiro {
        Oshiro {
            position,
            visible: true,
            scale: point(side, 1.0),
            bob: 0.0,
            light: 1.0,
            glow: Some(Glow {
                above: 16.0,
                fades: (32.0, 64.0),
            }),
            animation: Animation::new(&OSHIRO_IDLE),
            wiggle: Wiggle::new(0.3, 2.0),
            expressive: true,
            shy: true,
            changed: false,
            moves_last: false,
        }
    }

    pub fn image(&self) -> Image {
        self.animation.image()
    }

    /// Whether he has turned into the boss. He is then in front of all but the
    /// textbox.
    pub fn is_changed(&self) -> bool {
        self.changed
    }

    /// Which part of his image goes on `position`, from its top left.
    pub fn justify(&self) -> (f32, f32) {
        if self.changed {
            Boss::JUSTIFY
        } else {
            (0.5, 0.667)
        }
    }

    /// Changes his looks with a wiggle. Returns the sound of a turn, if any.
    fn pop(&mut self, clip: &'static Clip, flip: bool) -> Option<Action> {
        if self.animation.plays(clip) {
            return None;
        }
        self.animation.play(clip);
        if flip {
            self.scale.x = -self.scale.x;
        }
        self.wiggle();
        flip.then(|| {
            let event = if self.scale.x < 0.0 {
                "event:/char/oshiro/chat_turn_left"
            } else {
                "event:/char/oshiro/chat_turn_right"
            };
            sound(event, self.position)
        })
    }

    fn update(
        &mut self,
        speaker: Option<&Portrait>,
        room: maps::Rect,
        delta: f32,
    ) -> Option<Action> {
        self.animation.update(delta);
        let turn = speaker.filter(|_| self.expressive).and_then(|speaker| {
            let sprite = speaker.sprite.as_deref().unwrap_or_default();
            let mood = speaker.animation.as_deref().unwrap_or_default();
            let aside = sprite.eq_ignore_ascii_case("oshiro")
                && mood.to_ascii_lowercase().starts_with("side");
            if aside && self.animation.plays(&OSHIRO_IDLE) {
                self.pop(&OSHIRO_SIDE, true)
            } else if !aside && self.animation.plays(&OSHIRO_SIDE) {
                self.pop(&OSHIRO_IDLE, true)
            } else {
                None
            }
        });
        self.visible &= !self.shy || is_within(self.position, room, 8, 16);
        if self.wiggle.time.is_some() {
            self.wiggle.update(delta);
            self.swell();
        }
        turn
    }

    fn wiggle(&mut self) {
        self.wiggle.start();
        self.swell();
    }

    fn swell(&mut self) {
        let swell = self.wiggle.value() * 0.2;
        self.scale.x = sign(self.scale.x) as f32 * (1.0 + swell);
        self.scale.y = 1.0 - swell;
    }

    /// His light goes out as he leaves the room. This follows his moves.
    fn shine(&mut self, room: maps::Rect, delta: f32) {
        let is_here = is_within(self.position, room, 16, 16);
        self.light = approach(self.light, f32::from(u8::from(is_here)), delta * 2.0);
    }
}

/// What Badeline's sprite plays. The level draws it, so this counts the frames
/// of her steps alone, for their sound.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moves {
    /// An animation of the `badeline` sprite in `Sprites.xml`.
    pub animation: &'static str,
    /// Goes up whenever the animation starts over.
    pub starts: u32,
    timer: f32,
}

impl Moves {
    /// A foot falls every sixth frame of her walk.
    const STEP_SECONDS: f32 = 0.06 * 6.0;

    /// Starts the animation, unless it already plays.
    fn play(&mut self, animation: &'static str) {
        if self.animation != animation {
            self.animation = animation;
            self.starts += 1;
            self.timer = 0.0;
        }
    }

    /// Returns whether a foot falls.
    fn update(&mut self, delta: f32) -> bool {
        self.timer += delta;
        let steps = self.animation == "walk" && self.timer >= Self::STEP_SECONDS;
        if steps {
            self.timer -= Self::STEP_SECONDS;
        }
        steps
    }
}

/// Badeline where a scene places her. She gives off a pale violet red light 8
/// pixels above her feet, which fades from 20 to 60.
#[derive(Clone)]
pub struct Double {
    /// The middle of her feet.
    pub position: Point,
    pub facing: Facing,
    pub moves: Moves,
    /// How far to draw her from `position` as she floats.
    pub float: Point,
    /// She swells for a moment when her mood changes.
    pub scale: f32,
    /// How far she floats at most, and which way.
    floatness: f32,
    float_way: Point,
    float_angle: f32,
    swell: Wiggle,
    /// What to go back to when the textbox shows no strong mood.
    mood_over: Option<&'static str>,
    /// She first moves on the tick after she comes.
    fresh: bool,
    /// She was here before the textbox, so she moves before it does and sees
    /// its changes a tick later.
    before_textbox: bool,
}

impl Double {
    fn new(position: Point) -> Double {
        Double {
            position,
            facing: Facing::Left,
            moves: Moves {
                animation: "fallSlow",
                starts: 0,
                timer: 0.0,
            },
            float: Point::default(),
            scale: 1.0,
            floatness: 2.0,
            float_way: point(0.0, 1.0),
            float_angle: 0.0,
            swell: Wiggle::new(0.5, 4.0),
            mood_over: None,
            fresh: true,
            before_textbox: false,
        }
    }

    /// The middle of her collider.
    fn center(&self) -> Point {
        shifted(self.position, 0.0, -4.0)
    }

    /// Returns whether she takes a step.
    fn update(&mut self, speaker: Option<&Portrait>, delta: f32) -> bool {
        let steps = self.moves.update(delta);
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
                    self.swell.start();
                }
            }
            self.moves.play(mood);
        } else if let Some(before) = self.mood_over.take() {
            if self.moves.animation == "angry" {
                self.swell.start();
            }
            self.moves.play(before);
        }
        self.swell.update(delta);
        self.scale = 1.0 + 0.25 * self.swell.value();
        self.float_angle += TAU * 0.25 * delta;
        let reach = self.float_angle.sin() * self.floatness;
        self.float = point(self.float_way.x * reach, self.float_way.y * reach);
        steps
    }
}

#[derive(Clone)]
pub struct Theo {
    pub position: Point,
    pub visible: bool,
    /// Negative widths mirror him, and negative heights hang him upside down.
    pub scale: Point,
    /// How far to draw him from `position`.
    pub offset: Point,
    animation: Animation,
    /// Crawls to here, and is gone.
    crawls_to: Option<f32>,
    /// Gives off a white light 4 pixels above his feet, which fades from 32 to
    /// 64. The Theo who looks out of the ceiling's vent does not.
    pub shines: bool,
}

impl Theo {
    const SPEED: f32 = 48.0;
    /// His `offset` below the ceiling's vent, hidden and shown.
    const IN_VENT: f32 = -24.0;
    const OUT_OF_VENT: f32 = -8.0;

    fn new(position: Point) -> Theo {
        Theo {
            position,
            visible: true,
            scale: point(1.0, 1.0),
            offset: Point::default(),
            animation: Animation::new(&THEO_IDLE),
            crawls_to: None,
            shines: false,
        }
    }

    /// The image's bottom centre goes on `position`.
    pub fn image(&self) -> Image {
        self.animation.image()
    }

    fn crawl_out(&mut self, room: maps::Rect) {
        self.scale.x = 1.0;
        self.animation.play(&THEO_CRAWL);
        self.crawls_to = Some((room.x + room.width + 280) as f32);
    }

    /// Returns false once he is gone.
    fn update(&mut self, delta: f32, actions: &mut Vec<Action>) -> bool {
        if self.animation.update(delta) {
            let frame = self.animation.frame;
            if self.animation.plays(&THEO_WALK) && frame.is_multiple_of(6) {
                actions.push(Action::Footstep(self.position));
            } else if frame == 0 && self.animation.plays(&THEO_CRAWL) {
                actions.push(sound("event:/char/theo/resort_crawl", self.position));
            } else if frame == 0 && self.animation.plays(&THEO_PULL_VENT) {
                actions.push(sound("event:/char/theo/resort_vent_tug", self.position));
            }
        }
        let Some(end) = self.crawls_to else {
            return true;
        };
        // He goes on the tick after he gets there.
        let crawls = self.position.x != end;
        self.position.x = approach(self.position.x, end, 20.0 * delta);
        crawls
    }
}

/// The cover of a vent, `scenery/grate`. The middle of its top edge goes on
/// `position`.
#[derive(Clone)]
pub struct Grate {
    pub position: Point,
    pub rotation: f32,
    pub alpha: f32,
    /// How far to draw it to the right of `position`.
    pub offset: f32,
    /// In the ceiling, not in a wall.
    overhead: bool,
    falling: Option<Point>,
    /// Seconds left to rattle.
    rattle: f32,
}

impl Grate {
    fn new(position: Point, overhead: bool) -> Grate {
        Grate {
            position,
            rotation: if overhead { 0.0 } else { PI / 2.0 },
            alpha: 1.0,
            offset: 0.0,
            overhead,
            falling: None,
            rattle: 0.0,
        }
    }

    fn fall(&mut self) -> Action {
        let (speed, event) = if self.overhead {
            let event = "event:/char/theo/resort_ceilingvent_popoff";
            (point(40.0, 200.0), event)
        } else {
            let event = "event:/char/theo/resort_vent_tumble";
            (point(-120.0, -120.0), event)
        };
        self.falling = Some(speed);
        sound(event, self.position)
    }

    /// Returns false once it has faded.
    fn update(&mut self, world: &World, clock: f32, delta: f32) -> bool {
        if self.rattle > 0.0 {
            self.rattle -= delta;
            if calc::scene_interval(clock, delta, 0.05) {
                self.offset = 1.0 - self.offset;
            }
        }
        let Some(speed) = &mut self.falling else {
            return true;
        };
        let (drag, gravity, corner) = if self.overhead {
            (80.0, 200.0, (-1.0, 0.0))
        } else {
            (120.0, 400.0, (-2.0, -1.0))
        };
        speed.x = approach(speed.x, 0.0, delta * drag);
        speed.y += gravity * delta;
        self.position = shifted(self.position, speed.x * delta, speed.y * delta);
        let Point { x, y } = self.position;
        let below = pixels(x + corner.0, y + corner.1 + 2.0, 2.0, 2.0);
        if speed.y > 0.0 && world.solid_at(below).is_some() {
            speed.y *= -0.25;
        }
        let spin = if self.overhead {
            1.0
        } else {
            speed.x.hypot(speed.y) * 0.05
        };
        self.rotation += delta * spin;
        self.alpha -= delta;
        self.alpha > 0.0
    }
}

/// Whom or what the player talks to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Listener {
    Lobby,
    Clutter,
    Suite,
    Vents,
    Pico8,
    Bell,
}

/// Where the player can talk to someone. No room has two at once.
#[derive(Clone)]
struct Talker {
    listener: Listener,
    /// The listener's feet, which the rest is measured from.
    at: Point,
    area: Rect,
    prompt: Point,
    enabled: bool,
    hover_time: f32,
    cooldown: f32,
    hovered: bool,
    lit: bool,
}

impl Talker {
    fn new(listener: Listener, at: Point) -> Talker {
        let (area, prompt) = match listener {
            Listener::Lobby => (Rect::new(-30, -16, 42, 32), point(-12.0, -24.0)),
            Listener::Clutter => (Rect::new(-24, -8, 48, 8), point(0.0, -24.0)),
            Listener::Suite => (Rect::new(-16, -8, 32, 8), point(0.0, -24.0)),
            Listener::Vents => (Rect::new(-16, 0, 32, 100), point(0.0, -8.0)),
            Listener::Pico8 => (Rect::new(-12, -8, 24, 8), point(0.0, -24.0)),
            Listener::Bell => (Rect::new(-8, -8, 16, 16), point(0.0, -24.0)),
        };
        Talker {
            listener,
            at,
            area,
            prompt,
            enabled: true,
            hover_time: 0.0,
            cooldown: 0.0,
            hovered: false,
            lit: false,
        }
    }

    /// Returns whether the player starts to talk. `shows` is whether the
    /// prompt is on screen, which keeps its look while a scene hides it.
    fn update(&mut self, body: Body, talk: bool, shows: bool, delta: f32) -> bool {
        let area = self.area.offset(self.at.x as i32, self.at.y as i32);
        let distance = self.at.x - body.x;
        self.hovered = self.enabled
            && body.in_control
            && body.hitbox.overlaps(area)
            && body.on_ground
            && body.y < area.bottom() as f32 + 4.0
            && (self.listener == Listener::Lobby
                || distance.abs() <= 16.0
                || body.facing.sign() == sign(distance));
        if !self.hovered {
            if shows {
                self.hover_time = 0.0;
            }
            return false;
        }
        self.hover_time += delta;
        let talks = talk && self.cooldown <= 0.0;
        if talks {
            self.cooldown = 0.1;
        }
        self.cooldown -= delta;
        talks
    }
}

// ---------------------------------------------------------------------------
// Things
// ---------------------------------------------------------------------------

/// A solid that the story switches on and off.
#[derive(Clone, Copy)]
struct Block {
    platform: PlatformId,
    solid: bool,
}

/// A kind of clutter, with a switch and a door to match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clutter {
    /// Linens.
    Red,
    /// Books.
    Green,
    /// Boxes.
    Yellow,
}

impl Clutter {
    /// In the order of the game's own numbers for them.
    const ALL: [Clutter; 3] = [Clutter::Red, Clutter::Green, Clutter::Yellow];

    fn named(name: &str) -> Option<Clutter> {
        let mut all = Clutter::ALL.into_iter();
        all.find(|color| format!("{color:?}").eq_ignore_ascii_case(name))
    }

    /// The atlas prefix of its images.
    pub fn image(self) -> &'static str {
        match self {
            Clutter::Red => "objects/resortclutter/red_",
            Clutter::Green => "objects/resortclutter/green_",
            Clutter::Yellow => "objects/resortclutter/yellow_",
        }
    }

    /// What it sounds like to step on it: the game's `SurfaceSoundIndex`.
    pub fn surface(self) -> i32 {
        match self {
            Clutter::Red => 17,
            Clutter::Yellow => 18,
            Clutter::Green => 19,
        }
    }

    /// Its switch's sound, and the seconds until the last thump.
    fn cleanup(self) -> (&'static str, f32) {
        match self {
            Clutter::Red => ("event:/game/03_resort/clutterswitch_linens", 6.15),
            Clutter::Green => ("event:/game/03_resort/clutterswitch_books", 6.366),
            Clutter::Yellow => ("event:/game/03_resort/clutterswitch_boxes", 6.066),
        }
    }
}

/// The dark behind some clutter, and the solid that holds the player.
///
/// Draw it black: 0.7 opaque and 2 pixels taller while it is solid, which also
/// blocks light, and 0.3 once it is not.
#[derive(Clone)]
pub struct ClutterBase {
    pub area: Rect,
    pub color: Clutter,
    block: Block,
}

impl ClutterBase {
    pub fn is_solid(&self) -> bool {
        self.block.solid
    }
}

/// One piece of clutter, only for show. It floats unless it, or what is under
/// it, stands on the ground.
#[derive(Clone)]
pub struct ClutterPiece {
    /// Its top left corner.
    pub position: Point,
    pub color: Clutter,
    /// The frame of [`Clutter::image`].
    pub frame: usize,
    /// How far to draw it below `position`.
    pub float: f32,
    /// Not tidied away yet.
    pub visible: bool,
    size: (f32, f32),
    /// Those that it rests on.
    below: Vec<usize>,
    grounded: bool,
    open_top: bool,
    open_left: bool,
    open_right: bool,
    delay: f32,
    timer: f32,
}

impl ClutterPiece {
    /// Whether the player stands on it or holds on to it.
    fn carries(&self, body: Body) -> bool {
        let (left, top) = (self.position.x, self.position.y);
        let (right, bottom) = (left + self.size.0, top + self.size.1);
        let player = body.hitbox;
        let (player_left, player_right) = (player.x as f32, player.right() as f32);
        let (player_top, player_bottom) = (player.y as f32, player.bottom() as f32);
        let beside = player_bottom > top && player_top < bottom;
        let stands = self.open_top
            && player_right > left
            && player_left < right
            && player_bottom >= top - 1.0
            && player_bottom <= top + 4.0;
        let holds_left =
            self.open_left && player_right >= left - 1.0 && player_right < left + 4.0 && beside;
        let holds_right =
            self.open_right && player_left <= right + 1.0 && player_left > right - 4.0 && beside;
        stands || (body.climbing && (holds_left || holds_right))
    }

    fn update(&mut self, delta: f32) {
        self.timer += delta;
        self.delay -= delta;
        if self.delay <= 0.0 {
            let column = (self.position.x as i32 / 16) as f32;
            let wave = (column * 0.25 + self.timer * 2.0).sin();
            self.float = approach(self.float, -(wave + 1.0) / 2.0 - 1.0, delta * 4.0);
        }
    }
}

/// Fills a room's clutter areas with pieces, the largest that fit first.
fn lay_clutter(
    areas: &[ClutterBase],
    bounds: maps::Rect,
    world: &World,
    art: &ClutterArt,
    random: &mut Random,
) -> Vec<ClutterPiece> {
    #[derive(Clone, Copy, Default)]
    struct Tile {
        color: Option<Clutter>,
        wall: bool,
        piece: Option<usize>,
    }
    // One row more than the room has, so that clutter finds its floor there.
    let (columns, rows) = (bounds.width / 8, bounds.height / 8 + 1);
    let index = |x: i32, y: i32| (y * columns + x) as usize;
    let mut tiles = vec![Tile::default(); (columns * rows) as usize];
    for y in 0..rows {
        for x in 0..columns {
            let tile = world.terrain().tile(bounds.x / 8 + x, bounds.y / 8 + y);
            tiles[index(x, y)].wall = tile != '0';
        }
    }
    let mut open = Vec::new();
    for base in areas.iter().filter(|base| base.block.solid) {
        let area = base.area.offset(-bounds.x, -bounds.y);
        for x in (area.x / 8).max(0)..(area.right() / 8).min(columns) {
            for y in (area.y / 8).max(0)..(area.bottom() / 8).min(rows) {
                tiles[index(x, y)].color = Some(base.color);
                open.push((x, y));
            }
        }
    }
    random.shuffle(&mut open);

    // The frames of each size, the largest size first.
    let sets = Clutter::ALL.map(|color| {
        let mut sets: Vec<((i32, i32), Vec<usize>)> = Vec::new();
        for (frame, size) in art.sizes[color as usize].iter().enumerate() {
            match sets.iter_mut().find(|set| set.0 == *size) {
                Some(set) => set.1.push(frame),
                None => sets.push((*size, vec![frame])),
            }
        }
        sets.sort_by_key(|((width, height), _)| -(width * height));
        sets
    });
    let mut pieces: Vec<ClutterPiece> = Vec::new();
    for (x, y) in open {
        let tile = tiles[index(x, y)];
        let (Some(color), None) = (tile.color, tile.piece) else {
            continue;
        };
        let covered = |(width, height): (i32, i32)| {
            (x..x + width).flat_map(move |x| (y..y + height).map(move |y| (x, y)))
        };
        let fits = |size: (i32, i32)| {
            x + size.0 <= columns
                && y + size.1 <= rows
                && covered(size).all(|(x, y)| {
                    let tile = tiles[index(x, y)];
                    tile.piece.is_none() && tile.color == Some(color)
                })
        };
        let (size, frames) = sets[color as usize]
            .iter()
            .find(|(size, _)| fits(*size))
            .expect("every colour has a piece of one tile");
        for (x, y) in covered(*size) {
            tiles[index(x, y)].piece = Some(pieces.len());
        }
        pieces.push(ClutterPiece {
            position: point((bounds.x + x * 8) as f32, (bounds.y + y * 8) as f32),
            color,
            frame: frames[random.below(frames.len())],
            float: 0.0,
            visible: true,
            size: ((size.0 * 8) as f32, (size.1 * 8) as f32),
            below: Vec::new(),
            grounded: false,
            open_top: false,
            open_left: false,
            open_right: false,
            delay: 0.0,
            timer: 0.0,
        });
    }

    // What holds up what.
    let mut above = vec![Vec::new(); pieces.len()];
    for y in 0..rows {
        for x in 0..columns {
            let Some(this) = tiles[index(x, y)].piece else {
                continue;
            };
            let empty = |x: i32, y: i32| {
                let tile = tiles[index(x, y)];
                !tile.wall && tile.color.is_none()
            };
            let piece = &mut pieces[this];
            piece.open_top |= y == 0 || empty(x, y - 1);
            piece.open_left |= x == 0 || empty(x - 1, y);
            piece.open_right |= x == columns - 1 || empty(x + 1, y);
            if y == rows - 1 {
                continue;
            }
            let under = tiles[index(x, y + 1)];
            if under.wall {
                piece.grounded = true;
            } else if let Some(other) = under.piece.filter(|other| *other != this)
                && !piece.below.contains(&other)
            {
                piece.below.push(other);
                above[other].push(this);
            }
        }
    }
    let mut grounded: Vec<usize> = (0..pieces.len())
        .filter(|piece| pieces[*piece].grounded)
        .collect();
    while let Some(piece) = grounded.pop() {
        for other in &above[piece] {
            if !std::mem::replace(&mut pieces[*other].grounded, true) {
                grounded.push(*other);
            }
        }
    }
    pieces
}

/// A piece of clutter on its way to a cabinet, in front of everything.
#[derive(Clone)]
pub struct Flyer {
    /// Its middle.
    pub position: Point,
    pub color: Clutter,
    pub frame: usize,
    pub scale: f32,
}

/// Its image's middle is 8 pixels right of and below `position`. It goes in
/// front of everything but each [`Flyer`].
#[derive(Clone)]
pub struct Cabinet {
    pub position: Point,
    animation: Animation,
    open: bool,
}

impl Cabinet {
    pub fn image(&self) -> Image {
        self.animation.image()
    }
}

/// The large button that has one kind of clutter tidied away.
#[derive(Clone)]
pub struct Switch {
    /// Its solid's top left corner. The image's bottom centre goes 16 pixels to
    /// the right and [`Switch::image_y`] below.
    pub position: Point,
    pub color: Clutter,
    pub scale_x: f32,
    /// Where its light fades from and to, 16 pixels right of and 1 above
    /// `position`. It is the colour `Aqua`.
    pub light: (f32, f32),
    pub is_pressed: bool,
    animation: Animation,
    platform: PlatformId,
    /// Where it rests, and how fast it goes there.
    rest_y: f32,
    speed: f32,
    stood_on: bool,
}

impl Switch {
    pub fn image(&self) -> Image {
        self.animation.image()
    }

    pub fn image_y(&self) -> f32 {
        if self.is_pressed { 18.0 } else { 16.0 }
    }

    /// The atlas image of its icon, centred 16 pixels right of and 8 below
    /// `position`. It is gone once the switch is pressed.
    pub fn icon(&self) -> Option<&'static str> {
        (!self.is_pressed).then_some(match self.color {
            Clutter::Red => "objects/resortclutter/icon_red",
            Clutter::Green => "objects/resortclutter/icon_green",
            Clutter::Yellow => "objects/resortclutter/icon_yellow",
        })
    }

    fn press(&mut self, world: &mut World) {
        self.is_pressed = true;
        self.rest_y += 10.0;
        self.light = (24.0, 48.0);
        self.animation.play(&SWITCH_ACTIVE);
        let platform = world.platform_mut(self.platform);
        platform.expect("the switch is in the world").rect.y += 10;
        self.position.y += 10.0;
    }
}

/// A door that Oshiro's ghostly power holds shut.
#[derive(Clone)]
pub struct GhostDoor {
    /// Its image's middle goes on the middle of this.
    pub area: Rect,
    pub visible: bool,
    /// It opens for the switch of this colour. The lobby's has none.
    color: Option<Clutter>,
    animation: Animation,
    wiggle: Wiggle,
    block: Block,
}

impl GhostDoor {
    pub fn image(&self) -> Image {
        self.animation.image()
    }

    pub fn scale(&self) -> f32 {
        1.0 - self.wiggle.value() * 0.2
    }

    fn position(&self) -> Point {
        point(self.area.x as f32, self.area.y as f32)
    }

    fn set_shut(&mut self, shut: bool) {
        self.visible = shut;
        self.block.solid = shut;
    }

    fn open(&mut self) -> Action {
        self.animation.play(&GHOST_DOOR_OPEN);
        self.block.solid = false;
        sound("event:/game/03_resort/forcefield_vanish", self.position())
    }

    fn bump(&mut self) -> Action {
        self.wiggle.start();
        sound("event:/game/03_resort/forcefield_bump", self.position())
    }
}

/// A door that swings open for whoever walks through it. The bottom centre of
/// its image goes on `position`.
#[derive(Clone)]
pub struct Door {
    pub position: Point,
    /// Whether to mirror it: it opened for someone on its left.
    pub mirrored: bool,
    metal: bool,
    animation: Animation,
    /// Something solid stands in it, so it no longer opens.
    stuck: bool,
}

impl Door {
    fn new(at: Point, kind: Option<&str>) -> Self {
        let metal = kind.is_some_and(|kind| kind != "wood");
        Self {
            position: at,
            mirrored: false,
            metal,
            stuck: false,
            animation: Animation::new(if metal {
                &METAL_DOOR_IDLE
            } else {
                &WOOD_DOOR_IDLE
            }),
        }
    }

    pub fn image(&self) -> Image {
        self.animation.image()
    }

    /// Whether it blocks light: 2 pixels wide and 24 tall, over `position`.
    pub fn is_shut(&self) -> bool {
        self.animation.plays(&WOOD_DOOR_IDLE) || self.animation.plays(&METAL_DOOR_IDLE)
    }

    fn area(&self) -> Rect {
        let (x, y) = (self.position.x as i32, self.position.y as i32);
        Rect::new(x - 6, y - 23, 12, 22)
    }

    fn open(&mut self, from_x: f32) -> Option<Action> {
        let (open, close, event) = if self.metal {
            let event = "event:/game/03_resort/door_metal_open";
            (&METAL_DOOR_OPEN, &METAL_DOOR_CLOSE, event)
        } else {
            let event = "event:/game/03_resort/door_wood_open";
            (&WOOD_DOOR_OPEN, &WOOD_DOOR_CLOSE, event)
        };
        if self.is_shut() {
            self.animation.play(open);
            if from_x != self.position.x {
                self.mirrored = from_x < self.position.x;
            }
            return Some(sound(event, self.position));
        }
        if self.animation.plays(close) {
            self.animation = Animation::new(close);
        }
        None
    }

    fn update(&mut self, world: &World, delta: f32) -> Option<Action> {
        let was_shut = self.is_shut();
        self.animation.update(delta);
        self.stuck |= world.solid_at(self.area()).is_some();
        let event = if self.metal {
            "event:/game/03_resort/door_metal_close"
        } else {
            "event:/game/03_resort/door_wood_close"
        };
        (!was_shut && self.is_shut()).then(|| sound(event, self.position))
    }
}

/// A flap in the floor, open for good once someone has been through it. The
/// top left of its image goes 6 pixels below `position`.
#[derive(Clone)]
pub struct Trapdoor {
    pub position: Point,
    /// Someone pushes it up from below, so its image is upside down.
    pub lifted: bool,
    /// Whether it still blocks light: 24 pixels wide and 2 tall.
    pub is_shut: bool,
    animation: Animation,
}

impl Trapdoor {
    fn new(position: Point) -> Self {
        Self {
            position,
            lifted: false,
            is_shut: true,
            animation: Animation::new(&TRAPDOOR_IDLE),
        }
    }

    pub fn image(&self) -> Image {
        self.animation.image()
    }

    fn area(&self) -> Rect {
        Rect::new(self.position.x as i32, self.position.y as i32 + 6, 24, 4)
    }
}

fn touch_doors(
    doors: &mut [Door],
    flaps: &mut [Trapdoor],
    hurtbox: Rect,
    x: f32,
    speed_y: f32,
    actions: &mut Vec<Action>,
) -> Option<usize> {
    for door in doors.iter_mut().filter(|door| !door.stuck) {
        if door.area().overlaps(hurtbox) {
            actions.extend(door.open(x));
        }
    }
    let mut trapdoors = flaps.iter_mut();
    let index = trapdoors.position(|door| door.is_shut && door.area().overlaps(hurtbox))?;
    let trapdoor = &mut flaps[index];
    trapdoor.is_shut = false;
    let from_below = speed_y < 0.0;
    let event = if from_below {
        "event:/game/03_resort/trapdoor_frombottom"
    } else {
        trapdoor.animation.play(&TRAPDOOR_OPEN);
        "event:/game/03_resort/trapdoor_fromtop"
    };
    actions.push(sound(event, trapdoor.position));
    from_below.then_some(index)
}

/// Rooms without a Resort stage still use the same contacts, clips and sounds.
#[derive(Clone, Default)]
pub(crate) struct Doors {
    pub(crate) doors: Vec<Door>,
    pub(crate) trapdoors: Vec<Trapdoor>,
    lifting: Option<(usize, f32)>,
}

impl Doors {
    pub(crate) fn load(room: &Room) -> Self {
        let mut doors = Self::default();
        for e in &room.entities {
            let at = shifted(e.position, room.bounds.x as f32, room.bounds.y as f32);
            match e.name.as_str() {
                "door" => doors
                    .doors
                    .push(Door::new(at, e.attributes.text("type").as_deref())),
                "trapdoor" => doors.trapdoors.push(Trapdoor::new(at)),
                _ => {}
            }
        }
        doors
    }

    pub(crate) fn update(&mut self, player: &Player, world: &World) -> Vec<Action> {
        let mut actions = Vec::new();
        let hurt = player.hurtbox();
        let hurt = Rect::new(hurt.x, hurt.y, hurt.width, hurt.height);
        if player.state() != State::Dead
            && let Some(index) = touch_doors(
                &mut self.doors,
                &mut self.trapdoors,
                hurt,
                player.position().0 as f32,
                player.speed.y,
                &mut actions,
            )
        {
            self.lifting = Some((index, 0.1));
            let flap = &mut self.trapdoors[index];
            flap.lifted = true;
            flap.animation.play(&TRAPDOOR_LIFT);
        }
        for door in &mut self.doors {
            actions.extend(door.update(world, DELTA));
        }
        for flap in &mut self.trapdoors {
            flap.animation.update(DELTA);
        }
        if let Some((index, delay)) = &mut self.lifting {
            let flap = &mut self.trapdoors[*index];
            if flap.animation.done {
                if std::ptr::eq(flap.animation.clip, &TRAPDOOR_LIFT) {
                    *delay -= DELTA;
                    if *delay <= 0.0 {
                        flap.animation.play(&TRAPDOOR_DROP);
                    }
                } else {
                    flap.lifted = false;
                    flap.animation.play(&TRAPDOOR_OPEN);
                    self.lifting = None;
                }
            }
        }
        actions
    }
}

/// The suite's mirror. Its foot stands on `position`.
///
/// Until it is smashed, draw into an image of [`Mirror::SIZE`]: Oshiro 8 pixels
/// right and 4 up from where he stands before the mirror, the player 8 right,
/// then `badeline`, whose place counts from the image's top left, then
/// [`Mirror::glass`], or without that `glassfg` twice, either at `shine_alpha`.
/// That image goes over `glassbg` at `alpha`, and `resortframe` over all of it.
/// Every glass is cut to the same size. Once `smashed`, only `glassbreak09` shows. With `shards`, each `mirrormask`
/// also reflects the room.
#[derive(Clone)]
pub struct Mirror {
    pub position: Point,
    pub badeline: Option<Double>,
    pub shine_alpha: f32,
    pub alpha: f32,
    pub shards: bool,
    pub smashed: bool,
    glass: Option<Animation>,
}

impl Mirror {
    /// The size of `resortframe`, less its edges.
    pub const SIZE: (f32, f32) = (30.0, 27.0);
    /// The size of `glassbreak`.
    const GLASS: (f32, f32) = (54.0, 29.0);

    fn new(position: Point, smashed: bool) -> Mirror {
        Mirror {
            position,
            badeline: None,
            shine_alpha: 0.7,
            alpha: 0.7,
            shards: false,
            smashed,
            glass: None,
        }
    }

    /// Where the image goes.
    pub(crate) fn left_top(&self) -> Point {
        let (width, height) = Self::SIZE;
        point(self.position.x - width / 2.0, self.position.y - height)
    }

    /// The breaking glass, whose bottom centre goes on the image's.
    pub fn glass(&self) -> Option<Image> {
        self.glass.as_ref().map(Animation::image)
    }
}

/// The end of the roof. Its solid is as wide as the tiles and 2 pixels tall.
#[derive(Clone)]
pub struct Roof {
    /// Its top left corner.
    pub position: Point,
    /// How far to draw all of it from `position` while it shakes.
    pub shake: Point,
    /// From left to right. The first never moves.
    pub tiles: Vec<RoofTile>,
    width: f32,
    block: Block,
    shaking: f32,
    /// Counts the blows, because each stops the wobble of the last.
    blows: u32,
    falling: bool,
}

#[derive(Clone)]
pub struct RoofTile {
    /// Its atlas image.
    pub image: &'static str,
    /// Its middle, from the roof's `position`.
    pub offset: Point,
    pub rotation: f32,
}

/// A dust creature of the room, `spinner` in the map, that comes out of Oshiro.
/// While the scene shows these, draw and move the room's own to match.
#[derive(Clone)]
pub struct Creature {
    /// Its ID in the map.
    pub id: i32,
    pub position: Point,
    pub scale: f32,
    pub visible: bool,
    home: Point,
}

/// Oshiro's memo on the 1920x1080 screen that text is laid out on. The middle
/// of the page's top edge goes on `position`.
#[derive(Clone, Default)]
pub struct Memo {
    pub position: Point,
    pub rotation: f32,
    pub alpha: f32,
    timer: f32,
    closing: bool,
}

impl Memo {
    /// `memo` of the Memo atlas, at 1.5 of its size.
    pub const SIZE: (f32, f32) = (936.0, 1380.0);
    const TEXT_WIDTH: f32 = Self::SIZE.0 - 120.0;
    const TEXT_SCALE: f32 = 0.75;
    const LINE_WIDTH: i32 = 1088;

    /// Where to centre `textboxbutton`. It drops for a quarter of each second.
    pub fn button(&self) -> Option<Point> {
        let drop = if self.timer % 1.0 < 0.25 { 6.0 } else { 0.0 };
        (!self.closing).then(|| {
            let (width, height) = Self::SIZE;
            shifted(self.position, width / 2.0 + 40.0, height + drop)
        })
    }
}

/// The bolt that strikes angry Oshiro at the end. The middle of its image's
/// left edge goes on `position`.
#[derive(Clone)]
pub struct Bolt {
    pub position: Point,
    pub rotation: f32,
    animation: Animation,
}

impl Bolt {
    pub fn image(&self) -> Image {
        self.animation.image()
    }
}

/// Black closing in on a circle.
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

// ---------------------------------------------------------------------------
// Angry Oshiro
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// Off screen, until the player gets going.
    Waiting,
    /// Keeps up with the player at the view's left edge.
    Chase,
    ChargeUp,
    Attack,
    /// The player jumped on his head.
    Hurt,
    /// A scene moves him.
    Directed,
}

/// Oshiro turned into an angry ghost. He flies across the view at the player,
/// kills on touch, and falls when jumped on from above.
#[derive(Clone)]
pub struct Boss {
    /// The middle of his image, which `scale`, `rotation` and `shake` go about.
    pub position: Point,
    pub visible: bool,
    pub scale: Point,
    pub rotation: f32,
    /// How far to draw him from `position`.
    pub shake: Point,
    animation: Animation,
    lightning: Option<Animation>,
    mode: Mode,
    /// Where the current mode's coroutine is, and how long it still waits.
    step: u8,
    wait: f32,
    /// From the view's left edge.
    offset: f32,
    /// How many times he has charged, for [`Boss::PAUSES`].
    charges: usize,
    /// The middle of his collider, from `position`.
    middle_x: f32,
    collides: bool,
    /// He is back behind the left edge and has yet to form again.
    reforms: bool,
    leaves: bool,
    entered: bool,
    /// How fast he follows the player up and down.
    climb_speed: f32,
    attack_speed: f32,
    dread: f32,
    dread_speed: f32,
    /// Seconds until his charge sounds.
    roar: Option<f32>,
    shaking: f32,
}

impl Boss {
    const JUSTIFY: (f32, f32) = (0.5, 0.5);
    const RADIUS: f32 = 14.0;
    const MIDDLE: (f32, f32) = (3.0, 4.0);
    const HIDDEN: f32 = -48.0;
    /// Seconds between charges, in turn.
    const PAUSES: [f32; 5] = [1.0, 2.0, 3.0, 2.0, 3.0];

    fn new(position: Point, from_scene: bool) -> Boss {
        Boss {
            position,
            visible: false,
            scale: point(1.0, 1.0),
            rotation: 0.0,
            shake: Point::default(),
            animation: Animation::new(&BOSS_IDLE),
            lightning: None,
            mode: if from_scene {
                Mode::Chase
            } else {
                Mode::Waiting
            },
            step: 0,
            wait: 0.0,
            offset: Self::HIDDEN,
            charges: 0,
            middle_x: Self::MIDDLE.0,
            collides: true,
            reforms: false,
            leaves: false,
            entered: false,
            climb_speed: if from_scene { 0.0 } else { 100.0 },
            attack_speed: 0.0,
            dread: 0.0,
            dread_speed: 0.0,
            roar: None,
            shaking: 0.0,
        }
    }

    pub fn image(&self) -> Image {
        self.animation.image()
    }

    /// The lightning of a charge. The middle of its image's left edge goes 2
    /// pixels left of the view and 6 below his `position`.
    pub fn lightning(&self) -> Option<Image> {
        self.lightning.as_ref().map(Animation::image)
    }

    fn middle(&self) -> Point {
        shifted(self.position, self.middle_x, Self::MIDDLE.1)
    }

    fn top(&self) -> f32 {
        self.middle().y - Self::RADIUS
    }

    fn enter(&mut self, mode: Mode) {
        self.mode = mode;
        self.step = 0;
        self.wait = 0.0;
        match mode {
            Mode::Chase => self.animation.play(&BOSS_IDLE),
            Mode::Hurt => self.animation = Animation::new(&BOSS_HURT),
            Mode::Attack => {
                self.attack_speed = 0.0;
                self.dread = 0.3;
                self.dread_speed = 4.0;
            }
            _ => {}
        }
    }

    /// Whether his body touches a rect.
    fn touches(&self, rect: Rect) -> bool {
        let Point { x, y } = self.middle();
        let near_x = x.clamp(rect.x as f32, rect.right() as f32);
        let near_y = y.clamp(rect.y as f32, rect.bottom() as f32);
        self.collides && (near_x - x).hypot(near_y - y) < Self::RADIUS
    }

    /// Whether his head, a strip on top of him, touches a rect.
    fn head_touches(&self, rect: Rect) -> bool {
        let Point { x, y } = self.position;
        self.collides
            && x + 17.0 > rect.x as f32
            && x - 11.0 < rect.right() as f32
            && y - 5.0 > rect.y as f32
            && y - 11.0 < rect.bottom() as f32
    }

    /// Back behind the left edge, to come again.
    fn go_round(&mut self, view_left: f32) {
        self.position.x = view_left + Self::HIDDEN;
        self.offset = Self::HIDDEN;
        self.reforms = true;
        self.visible = false;
        self.enter(Mode::Chase);
    }

    fn squish(&mut self) {
        self.scale = point(1.3, 0.5);
        self.shaking = 0.5;
    }

    /// Follows the player's height at most this fast.
    fn follow(&mut self, player: Option<Body>, room: maps::Rect, step: f32) {
        if let Some(player) = player {
            let target = Self::height(player.hitbox, room);
            self.position.y = approach(self.middle().y, target, step) - Self::MIDDLE.1;
        }
    }

    /// The height he makes for: the player's, but within the room.
    fn height(player: Rect, room: maps::Rect) -> f32 {
        let (top, bottom) = (room.y + 8, room.y + room.height - 8);
        center(player).y.clamp(top as f32, bottom as f32)
    }
}

impl Stage {
    /// Starts a scene on the next tick, after the player moves.
    fn queue_scene(&mut self, scene: Cutscene, script: Script) {
        self.coming = Some(scene);
        self.late.push(script);
    }

    /// What happens when the player's own move brings them to him.
    fn touch_boss(&mut self) {
        let (Some(boss), Some(body)) = (&mut self.boss, &mut self.body) else {
            return;
        };
        if body.dead {
            return;
        }
        let hurtbox = body.hurtbox;
        let on_top = hurtbox.bottom() as f32 <= boss.top() + 6.0;
        if boss.mode == Mode::Attack && on_top && boss.head_touches(hurtbox) {
            self.actions.extend([
                sound("event:/game/general/thing_booped", boss.position),
                Action::Effect(Effect::Freeze(0.2)),
                Action::Bounce {
                    from_y: boss.top() + 2.0,
                },
                Action::StopSound(Voice::Precharge),
                Action::StopSound(Voice::Charge),
            ]);
            boss.dread = 0.0;
            boss.dread_speed = 0.5;
            boss.enter(Mode::Hurt);
        }
        let player = center(hurtbox);
        let middle = boss.middle();
        let is_past = middle.x >= player.x + 4.0 && boss.animation.plays(&BOSS_RESPAWN);
        if boss.mode != Mode::Hurt && !is_past && boss.touches(hurtbox) {
            let away = distance(middle, player);
            let direction = if away == 0.0 {
                (1.0, 0.0)
            } else {
                ((player.x - middle.x) / away, (player.y - middle.y) / away)
            };
            // They are dead from this tick on, so time no longer slows for them.
            body.dead = true;
            let kill = Effect::Kill { direction };
            self.actions.push(Action::Effect(kill));
        }
    }

    fn update_boss(&mut self) {
        let Some(mut boss) = self.boss.take() else {
            return;
        };
        let player = self.body.filter(|body| !body.dead);
        let room = self.bounds;
        let delta = self.delta;
        boss.animation.update(delta);
        if let Some(lightning) = &mut boss.lightning {
            lightning.update(delta);
        }
        boss.lightning = boss.lightning.take().filter(|it| !it.done);
        if boss.shaking > 0.0 {
            boss.shaking -= delta;
            if boss.shaking <= 0.0 {
                boss.shake = Point::default();
            } else if calc::scene_interval(self.clock, delta, 0.05) {
                let shake = self.random.shake();
                boss.shake = point(shake.x * 2.0, shake.y * 2.0);
            }
        }
        let stays = self.act_as_boss(&mut boss, player);
        if let Some(left) = &mut boss.roar {
            *left -= delta;
            if *left <= 0.0 {
                boss.roar = None;
                self.actions.push(Action::StartSound {
                    voice: Voice::Charge,
                    event: "event:/char/oshiro/boss_charge",
                    at: boss.position,
                });
            }
        }

        boss.scale.x = approach(boss.scale.x, 1.0, 0.6 * delta);
        boss.scale.y = approach(boss.scale.y, 1.0, 0.6 * delta);
        if !boss.reforms {
            boss.visible = boss.position.x > room.x as f32 - Boss::RADIUS;
        }
        boss.climb_speed = approach(boss.climb_speed, 100.0, 300.0 * delta);
        if boss.mode == Mode::Directed {
            self.pace = 1.0;
            self.anxiety = 0.0;
        } else {
            // Time slows down as he comes close, unless he will miss.
            let middle = boss.middle();
            self.time_rate = player
                .map(|player| center(player.hitbox))
                .filter(|_| boss.mode == Mode::Attack && boss.attack_speed > 200.0)
                .filter(|player| middle.x < player.x + 4.0)
                .map_or(1.0, |player| {
                    let near = lerp(0.5, 1.0, part(player.x - middle.x, 30.0, 80.0));
                    let miss = part((player.y - middle.y).abs(), 32.0, 48.0);
                    lerp(near, 1.0, miss)
                });
            let pace = (self.time_rate - 0.5) / 0.5;
            self.pace = approach(self.pace, pace, delta * 8.0);
            self.anxiety = approach(self.anxiety, boss.dread, boss.dread_speed * delta);
        }
        if stays {
            self.boss = Some(boss);
        }
    }

    /// Returns false once he has left for good.
    fn act_as_boss(&mut self, boss: &mut Boss, player: Option<Body>) -> bool {
        let (delta, room, left) = (self.delta, self.bounds, self.view_left());
        match boss.mode {
            Mode::Waiting => {
                let goes =
                    |player: Body| player.speed != Vec2::ZERO && player.x > (room.x + 48) as f32;
                if player.is_some_and(goes) {
                    boss.enter(Mode::Chase);
                }
            }
            Mode::Chase => {
                if !boss.entered && boss.offset >= -16.0 && !boss.reforms {
                    let event = "event:/char/oshiro/boss_enter_screen";
                    self.actions.push(sound(event, boss.position));
                    boss.entered = true;
                }
                if boss.reforms && boss.offset >= 0.0 {
                    boss.middle_x = -48.0;
                    boss.visible = true;
                    boss.animation.play(&BOSS_RESPAWN);
                    boss.reforms = false;
                    if player.is_some() {
                        let event = "event:/char/oshiro/boss_reform";
                        self.actions.push(sound(event, boss.position));
                    }
                }
                boss.offset = approach(boss.offset, 20.0, 80.0 * delta);
                boss.position.x = left + boss.offset;
                boss.middle_x = approach(boss.middle_x, Boss::MIDDLE.0, delta * 128.0);
                boss.collides = boss.visible;
                if !boss.animation.plays(&BOSS_RESPAWN) {
                    boss.follow(player, room, boss.climb_speed * delta);
                }
            }
            Mode::ChargeUp => {
                boss.offset = approach(boss.offset, 0.0, 40.0 * delta);
                boss.position.x = left + boss.offset;
                boss.follow(player, room, 30.0 * delta);
            }
            Mode::Attack => {
                boss.position.x += boss.attack_speed * delta;
                boss.attack_speed = approach(boss.attack_speed, 500.0, 2000.0 * delta);
                if boss.position.x >= left + VIEW.0 + 48.0 {
                    if boss.leaves {
                        return false;
                    }
                    boss.dread = 0.0;
                    boss.dread_speed = 0.5;
                    boss.go_round(left);
                } else if calc::scene_interval(self.clock, delta, 0.05) {
                    self.actions.push(Action::Trail);
                }
            }
            Mode::Hurt => {
                boss.position = shifted(boss.position, 100.0 * delta, 200.0 * delta);
                if boss.top() > (room.y + room.height + 20) as f32 {
                    if boss.leaves {
                        return false;
                    }
                    boss.go_round(left);
                }
            }
            Mode::Directed => {}
        }
        if boss.wait > 0.0 {
            boss.wait -= delta;
        } else {
            self.follow_boss_script(boss, player.is_some());
        }
        true
    }

    /// The next step of his mode's coroutine.
    fn follow_boss_script(&mut self, boss: &mut Boss, hunts: bool) {
        let step = boss.step;
        // A mode may outlast its coroutine by any time.
        boss.step = step.saturating_add(1);
        match (boss.mode, step) {
            (Mode::Chase, 0) => {
                boss.wait = if self.a_side {
                    Boss::PAUSES[boss.charges % Boss::PAUSES.len()]
                } else {
                    1.0
                };
            }
            (Mode::Chase, 1) => {
                if self.a_side {
                    boss.charges += 1;
                }
                self.actions.push(Action::StartSound {
                    voice: Voice::Precharge,
                    event: "event:/char/oshiro/boss_precharge",
                    at: boss.position,
                });
                boss.animation.play(&BOSS_CHARGE);
                boss.wait = 0.7;
            }
            (Mode::Chase, 2) if hunts => {
                boss.roar = Some(0.216);
                boss.enter(Mode::ChargeUp);
            }
            (Mode::Chase, 2) => boss.animation.play(&BOSS_IDLE),
            (Mode::ChargeUp, 0) => {
                self.actions.push(Action::Effect(Effect::Freeze(0.05)));
                self.anxiety = 0.3;
                boss.lightning = Some(Animation::new(&LIGHTNING));
                boss.wait = 0.3;
            }
            (Mode::ChargeUp, 1) if hunts => {
                boss.enter(Mode::Attack);
                self.actions.push(shake((1.0, 0.0), 0.3));
            }
            (Mode::ChargeUp, 1) => boss.enter(Mode::Chase),
            (Mode::Attack, 0) => boss.wait = 0.1,
            (Mode::Attack, 1) => {
                boss.dread = 0.0;
                boss.dread_speed = 0.5;
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// The stage
// ---------------------------------------------------------------------------

/// What a `{trigger}` in a text stands for.
#[derive(Clone, Copy)]
enum Cue {
    ZoomOut,
    Collapse,
    PaceLeft,
    PaceRight,
    StandUp,
    WalkLeft,
    WalkRight,
    FirstDust,
    MoreDust,
    ShadowAppears,
    ShadowBreaksOut,
    ShadowLeaves,
    Wander,
    Console,
    JumpBack,
    CollapseInSuite,
    Pause,
    WalkAway,
    TurnAround,
    OshiroEnters,
    OshiroAngers,
    Smash,
    OshiroTurns,
    LeaveVent,
    GoToVent,
    RemoveVent,
    GivePhone,
}

/// How the suite's ceiling goes.
#[derive(Clone)]
enum Opening {
    /// Badeline breaks through it.
    Smashed,
    /// The scene was skipped, so it is just gone.
    Skipped,
}

/// Everything the scripts share.
#[derive(Clone)]
struct Stage {
    texts: Rc<Texts>,
    room: String,
    bounds: maps::Rect,
    a_side: bool,
    input: Input,
    camera: Point,
    clock: f32,
    /// How long this tick is for all that `time_rate` slows down.
    delta: f32,
    time_rate: f32,
    lighting: f32,
    lighting_add: f32,
    /// The dark as it was before the lobby's scene.
    usual_lighting: f32,
    /// The last value sent for each of the music's layers.
    layers: [Option<f32>; 2],

    body: Option<Body>,
    /// Backward walks face away from the destination and reverse the clip.
    backwards: bool,
    /// Where to put the player at the end of this tick.
    settles: Option<(i32, Way)>,
    /// Where the player's feet would land, while they fall off the roof.
    landing: i32,
    /// Put the camera where it belongs for them, after that.
    snaps_camera: bool,
    /// How far to draw the player below their feet.
    player_bob: f32,

    oshiro: Option<Oshiro>,
    /// Where he stands between walks, and how much is tidied, among clutter.
    home: Point,
    tidied: usize,
    /// Seconds since he last set out to pace.
    pace_timer: f32,
    /// Oshiro waits in untouched clutter for his first talk. The music
    /// follows how near the player is.
    expects_talk: bool,
    /// Light and bloom that come down on him in the lobby.
    limelight: Option<Limelight>,
    sparks: bool,
    machine_playing: bool,
    at_console: bool,
    launch_pico8: bool,
    /// The bell on his desk, once he has left it.
    bell: Option<Point>,
    /// The scene that starts once the player comes close enough.
    awaits: Option<Cutscene>,
    /// Which of his three requests he has made.
    asked: [bool; 3],
    boss: Option<Boss>,
    /// He comes on the next tick.
    boss_to_come: Option<Boss>,
    badeline: Option<Double>,
    theo: Option<Theo>,
    /// Where Theo stands beside the vent.
    vent_x: f32,
    grate: Option<Grate>,
    /// Seconds until Theo shakes the vent again, while he is in there.
    vent_dust: Option<f32>,
    talker: Option<Talker>,
    met_theo: bool,
    theo_knows_name: bool,
    memo_read: bool,
    sad_talks: usize,

    bases: Vec<ClutterBase>,
    pieces: Vec<ClutterPiece>,
    /// How many images each kind of clutter has.
    frames: [usize; 3],
    flyers: Vec<Option<Flyer>>,
    cabinets: Vec<Cabinet>,
    switch: Option<Switch>,
    ghost_doors: Vec<GhostDoor>,
    doors: Vec<Door>,
    trapdoors: Vec<Trapdoor>,
    mirror: Option<Mirror>,
    roof: Option<Roof>,
    creatures: Vec<Creature>,
    memo: Option<Memo>,
    bolt: Option<Bolt>,
    /// Opacity of the black behind the roof as lightning strikes.
    night: f32,
    cleared: [bool; 3],
    doors_open: bool,
    /// Set for the tick in which the ceiling goes.
    opening: Option<Opening>,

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
    anxiety: f32,
    anxiety_origin: Point,
    /// The anxiety that a scene wants, before its flicker.
    unease: f32,
    flicker: f32,
    /// How fast the screen's own effects run: `Distort.GameRate`.
    pace: f32,

    random: Random,
    actions: Vec<Action>,
    /// Scripts that start on the next tick, before or after the player moves.
    early: Vec<Script>,
    sways: Vec<Script>,
    late: Vec<Script>,
    /// A scene ended on this tick, so the late scripts must stop.
    scene_is_over: bool,
}

/// The light on Oshiro as he appears in the lobby.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limelight {
    /// The light's middle, from his feet. It fades from 32 to 64 pixels.
    pub offset: Point,
    pub alpha: f32,
    /// Opacity of the bloom 8 pixels above his feet, with a radius of 16.
    pub bloom: f32,
    /// Whether the light alone breaks the dark: `LightingRenderer.SetSpotlight`.
    pub is_alone: bool,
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

    /// Runs a script beside this one, from the next tick on.
    fn spawn(&self, script: impl Future<Output = ()> + 'static) {
        self.get().late.push(Box::pin(script));
    }

    fn act(&self, action: Action) {
        self.get().actions.push(action);
    }

    fn sound(&self, event: &'static str, at: Point) {
        self.act(sound(event, at));
    }

    fn set_flag(&self, flag: &'static str) {
        self.act(Action::SetFlag(flag, true));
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

    /// Calls `step` each tick with how far `seconds` have come, from 0 up to
    /// but not 1. This is the original's usual loop.
    async fn over(&self, seconds: f32, mut step: impl FnMut(f32)) {
        let mut progress = 0.0;
        while progress < 1.0 {
            step(progress);
            frame().await;
            progress += self.delta() / seconds;
        }
    }

    /// As [`Shared::over`], but each step comes a tick later, and none follows
    /// the last.
    async fn over_late(&self, seconds: f32, mut step: impl FnMut(f32)) {
        let mut progress = 0.0;
        while progress < 1.0 {
            frame().await;
            step(progress);
            progress += self.delta() / seconds;
        }
    }

    /// Runs a tween beside this script, from the next tick on. `step` gets how
    /// far it has come, up to 1. The result turns true once it has ended.
    fn tween(&self, seconds: f32, mut step: impl FnMut(&Shared, f32) + 'static) -> Rc<Cell<bool>> {
        let done = Rc::new(Cell::new(false));
        let (stage, ended) = (self.clone(), done.clone());
        self.spawn(async move {
            let mut left = seconds;
            loop {
                left -= stage.delta();
                step(&stage, 1.0 - left.max(0.0) / seconds);
                if left <= 0.0 {
                    break ended.set(true);
                }
                frame().await;
            }
        });
        done
    }

    // The cast

    fn body(&self) -> Body {
        self.get().body.expect("scripts run after the first look")
    }

    /// Starts a scene, with the player in its hands.
    fn begin(&self, cutscene: Cutscene) {
        self.get().cutscene = Some(cutscene);
        self.act(Action::StartDummy);
    }

    /// Ends the scene and hands the player back. What the scene still runs
    /// beside it ends too.
    fn end(&self) {
        let mut stage = self.get();
        stage.cutscene = None;
        stage.backwards = false;
        stage.actions.push(Action::EndDummy);
        stage.scene_is_over = true;
        stage.late.clear();
    }

    fn face(&self, facing: Facing) {
        self.act(Action::FacePlayer(facing));
    }

    fn oshiro<T>(&self, change: impl FnOnce(&mut Oshiro) -> T) -> T {
        change(self.get().oshiro.as_mut().expect("the script has Oshiro"))
    }

    fn oshiro_at(&self) -> Point {
        self.oshiro(|oshiro| oshiro.position)
    }

    fn theo<T>(&self, change: impl FnOnce(&mut Theo) -> T) -> T {
        change(self.get().theo.as_mut().expect("the script has Theo"))
    }

    fn badeline<T>(&self, change: impl FnOnce(&mut Double) -> T) -> T {
        let mut stage = self.get();
        change(stage.badeline.as_mut().expect("the script has Badeline"))
    }

    /// Badeline as the suite's mirror shows her.
    fn shadow<T>(&self, change: impl FnOnce(&mut Double) -> T) -> T {
        let mut stage = self.get();
        let mirror = stage.mirror.as_mut();
        let shadow = mirror.and_then(|mirror| mirror.badeline.as_mut());
        change(shadow.expect("the script has Badeline in the mirror"))
    }

    fn roof<T>(&self, change: impl FnOnce(&mut Roof) -> T) -> T {
        change(self.get().roof.as_mut().expect("the script has a roof"))
    }

    // The player

    /// Walks and runs release their speed to friction. Only an exact walk
    /// stops immediately and snaps back if the last step crossed the target.
    async fn walk_to(&self, x: f32) {
        self.travel(x, WALK_SPEED, None).await;
    }

    async fn run_to(&self, x: f32, animation: &'static str) {
        self.travel(x, RUN_SPEED, Some(animation)).await;
    }

    async fn travel(&self, x: f32, speed: f32, run: Option<&'static str>) {
        self.act(Action::StartDummy);
        let offset = || x - self.body().x;
        if offset().abs() <= 4.0 {
            return;
        }
        let side = sign(offset());
        let facing = facing(side);
        self.face(facing);
        if let Some(animation) = run {
            self.act(Action::PlayerAnimation(Some(animation)));
        }
        while offset().abs() > 4.0 && (run.is_some() || !self.body().wall(side)) {
            self.act(Action::WalkPlayer { facing, speed });
            frame().await;
        }
        self.act(Action::EndWalk);
    }

    async fn walk_to_exactly(&self, x: i32, backwards: bool) {
        self.act(Action::StartDummy);
        let offset = || x as f32 - self.body().x;
        let side = sign(offset());
        if side == 0 {
            return;
        }
        let front = if backwards { -side } else { side };
        let facing = facing(front);
        let speed = if backwards { -WALK_SPEED } else { WALK_SPEED };
        self.get().backwards = backwards;
        self.face(facing);
        let snap = loop {
            if offset() == 0.0 || self.body().wall(front) {
                break None;
            }
            if sign(offset()) != side {
                break Some(x);
            }
            self.act(Action::WalkPlayer { facing, speed });
            frame().await;
        };
        self.get().backwards = false;
        self.act(Action::EndExactWalk(snap));
    }

    fn pose(&self, animation: &'static str) {
        self.act(Action::PlayerAnimation(Some(animation)));
    }

    /// Goes to `spacing` pixels from `x` on `side`, or else on the side the
    /// player is on, and faces it. Oshiro may turn to face the player.
    async fn approach(&self, x: f32, spacing: i32, side: Option<i32>, turns: bool) {
        // They stop a tick before they set off.
        self.act(Action::StartDummy);
        let side = match side.unwrap_or_else(|| sign(self.body().x - x)) {
            0 => 1,
            side => side,
        };
        nested(self.walk_to_exactly(x as i32 + side * spacing, false)).await;
        self.face(facing(-side));
        if turns {
            self.oshiro(|oshiro| oshiro.scale.x = side as f32);
        }
        frame().await;
    }

    // Oshiro and Badeline

    /// Oshiro glides to `target`, faster and faster.
    async fn move_oshiro(&self, target: Point) {
        self.oshiro(|oshiro| {
            let side = sign(target.x - oshiro.position.x);
            if side != 0 {
                oshiro.scale.x = side as f32;
            }
            if !oshiro.changed {
                oshiro.animation.play(&OSHIRO_MOVE);
            }
        });
        let mut speed = 0.0;
        while self.oshiro_at() != target {
            let delta = self.delta();
            speed = approach(speed, Oshiro::SPEED, 160.0 * delta);
            self.oshiro(|oshiro| {
                oshiro.position = approach_point(oshiro.position, target, speed * delta);
            });
            frame().await;
        }
        self.oshiro(|oshiro| {
            if !oshiro.changed {
                oshiro.animation.play(&OSHIRO_IDLE);
            }
        });
        frame().await;
    }

    /// Oshiro leaves by the right, while the scene goes on without him.
    fn send_oshiro_off(&self, event: &'static str) {
        let from = self.oshiro_at();
        self.sound(event, from);
        let stage = self.clone();
        let edge = {
            let bounds = self.get().bounds;
            (bounds.x + bounds.width + 64) as f32
        };
        self.get().early.push(Box::pin(async move {
            stage.move_oshiro(point(edge, from.y)).await;
            stage.get().oshiro = None;
        }));
    }

    async fn pace(&self, left: bool) {
        let (home, event) = {
            let home = self.get().home;
            if left {
                let event = "event:/char/oshiro/move_04_pace_left";
                (shifted(home, -20.0, 0.0), event)
            } else {
                (home, "event:/char/oshiro/move_04_pace_right")
            }
        };
        let from = self.oshiro_at();
        if distance(from, home) > 8.0 {
            self.act(Action::StartSound {
                voice: Voice::Pacing,
                event,
                at: from,
            });
        }
        nested(self.move_oshiro(home)).await;
    }

    /// `her` is where to find Badeline: in the room or in the mirror.
    async fn float_to(&self, her: fn(&Shared, &mut dyn FnMut(&mut Double)), target: Point) {
        let mut way = Point::default();
        her(self, &mut |her| {
            her.moves.play("fallSlow");
            let from = her.position;
            let side = sign(target.x - from.x);
            if side != 0 {
                her.facing = facing(side);
            }
            let far = distance(from, target).max(f32::EPSILON);
            way = point(-(target.y - from.y) / far, (target.x - from.x) / far);
        });
        let mut speed = 0.0;
        loop {
            let delta = self.delta();
            let mut arrived = false;
            her(self, &mut |her| {
                arrived = her.position == target;
                if !arrived {
                    speed = approach(speed, 120.0, 240.0 * delta);
                    her.position = approach_point(her.position, target, speed * delta);
                    her.floatness = approach(her.floatness, 4.0, 8.0 * delta);
                    her.float_way = approach_point(her.float_way, way, delta * 12.0);
                }
            });
            if arrived {
                break;
            }
            frame().await;
        }
        loop {
            let delta = self.delta();
            let mut calm = false;
            her(self, &mut |her| {
                calm = her.floatness == 2.0;
                her.floatness = approach(her.floatness, 2.0, 8.0 * delta);
            });
            if calm {
                break;
            }
            frame().await;
        }
    }

    // The view

    /// The focus jumps, which does not show while nothing is zoomed.
    async fn zoom_to(&self, x: f32, y: f32) {
        self.get().zoom.focus = point(x, y);
        self.ease_zoom(2.0).await;
    }

    async fn zoom_back(&self) {
        self.ease_zoom(1.0).await;
        self.get().zoom = Zoom::default();
    }

    /// Every zoom of the chapter takes half a second.
    async fn ease_zoom(&self, to: f32) {
        let from = self.get().zoom.factor;
        let step = |progress| self.get().zoom.factor = lerp(from, to, sine_in_out(progress));
        self.over(0.5, step).await;
        self.get().zoom.factor = to;
    }

    /// Eases the camera from where it is.
    async fn camera_to(&self, to: Point, seconds: f32, ease: fn(f32) -> f32) {
        let from = self.get().camera;
        let step = |progress| self.move_camera(lerp_point(from, to, ease(progress)));
        self.over(seconds, step).await;
        self.move_camera(to);
    }

    fn move_camera(&self, to: Point) {
        self.get().move_camera(to);
    }

    fn start_fade(&self, seconds: f32, closing: bool) {
        self.get().wipe = Some(Wipe {
            percent: 0.0,
            seconds,
            closing,
            focus: None,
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
            if let Some(her) = &mut stage.badeline {
                her.before_textbox = true;
            }
        }
        while self.get().textbox.as_ref().is_some_and(Textbox::is_open) {
            frame().await;
        }
        self.get().textbox = None;
    }

    // Effects

    /// Badeline comes or goes in a puff.
    fn puff(&self, center: Point) {
        self.burst(center, 0.4);
        self.emit(Particle::Vanish, 12, center, point(6.0, 6.0), None);
    }

    fn burst(&self, at: Point, strength: f32) {
        self.act(Action::Burst {
            at,
            seconds: 0.5,
            radius: (24.0, 96.0),
            strength,
        });
    }

    fn emit(&self, kind: Particle, count: u32, at: Point, spread: Point, angle: Option<f32>) {
        self.act(Action::Particles {
            kind,
            count,
            at,
            spread,
            angle,
        });
    }

    fn shake(&self, seconds: f32) {
        self.act(shake((0.0, 0.0), seconds));
    }

    /// Changes the music's layers for as long as Oshiro talks in his halls.
    fn mix_for_oshiro(&self, talks: bool) {
        let mut stage = self.get();
        stage.set_music_layer(1, if talks { 0.0 } else { 1.0 });
        stage.set_music_layer(2, if talks { 1.0 } else { 0.0 });
    }

    fn set_music(&self, event: &'static str, progress: Option<i32>) {
        self.act(Action::SetMusic {
            event: Some(event),
            progress,
        });
    }
}

/// Badeline in the room, for [`Shared::float_to`].
fn in_room(stage: &Shared, change: &mut dyn FnMut(&mut Double)) {
    stage.badeline(change);
}

fn in_mirror(stage: &Shared, change: &mut dyn FnMut(&mut Double)) {
    stage.shadow(change);
}

// ---------------------------------------------------------------------------
// The lobby and the halls
// ---------------------------------------------------------------------------

async fn meet_in_lobby(stage: Shared) {
    stage.begin(Cutscene::Lobby);
    let usual = {
        let stage = &mut *stage.get();
        stage.usual_lighting = stage.lighting;
        stage.usual_lighting
    };
    let desk = stage.oshiro_at();
    stage.wait(0.5).await;
    nested(stage.walk_to(desk.x - 16.0)).await;
    stage.face(Facing::Right);
    stage.act(Action::StartSound {
        voice: Voice::LobbyIntro,
        event: "event:/game/03_resort/sequence_oshiro_intro",
        at: desk,
    });
    stage.wait(1.4).await;
    stage.shake(0.3);
    stage.get().light(usual + 0.5);
    while stage.get().lighting > usual {
        {
            let stage = &mut *stage.get();
            stage.light(stage.lighting - stage.delta * 4.0);
        }
        frame().await;
    }
    // A light comes down on where he will be, and all else goes dark.
    const LIGHT: Point = point(0.0, -8.0);
    stage.get().limelight = Some(Limelight {
        offset: LIGHT,
        alpha: 1.0,
        bloom: 1.0,
        is_alone: true,
    });
    stage.oshiro(|oshiro| oshiro.position.y -= 16.0);
    let lit = stage.tween(0.5, move |stage, progress| {
        let stage = &mut *stage.get();
        if let Some(limelight) = &mut stage.limelight {
            limelight.alpha = progress;
            limelight.bloom = progress;
            limelight.offset = lerp_point(shifted(LIGHT, 0.0, -48.0), LIGHT, progress);
        }
        stage.light(lerp(usual, 1.0, cube_out(progress)));
    });
    nested(ended(lit)).await;
    stage.wait(0.2).await;
    nested(stage.zoom_to(170.0, 126.0)).await;
    stage.wait(0.6).await;
    stage.shake(0.3);
    stage.oshiro(|oshiro| {
        oshiro.visible = true;
        oshiro.animation.play(&OSHIRO_APPEAR);
    });
    let back = stage.body().x as i32 - 12;
    nested(stage.walk_to_exactly(back, true)).await;
    stage.pose("shaking");
    stage.wait(0.6).await;
    stage.get().sparks = true;
    stage.wait(0.4).await;
    stage.get().sparks = false;
    stage.wait(0.2).await;
    stage.shake(0.3);
    stage.wait(1.4).await;
    if let Some(limelight) = &mut stage.get().limelight {
        limelight.is_alone = false;
    }
    let dimmed = stage.tween(0.5, move |stage, progress| {
        let stage = &mut *stage.get();
        stage.light(lerp(1.0, usual, progress));
        if let Some(limelight) = &mut stage.limelight {
            limelight.bloom = 1.0 - progress;
        }
    });
    while stage.oshiro_at().y != desk.y {
        let step = stage.delta() * 40.0;
        stage.oshiro(|oshiro| oshiro.position.y = approach(oshiro.position.y, desk.y, step));
        frame().await;
    }
    nested(ended(dimmed)).await;
    stage.act(Action::PlayMusic(Some("event:/music/lvl3/oshiro_theme")));
    stage.act(Action::PlayerAnimation(None));
    nested(stage.say(Line::FrontDesk, &[Cue::ZoomOut])).await;
    {
        let stage = &mut *stage.get();
        for door in stage.ghost_doors.iter_mut().filter(|door| door.block.solid) {
            stage.actions.push(door.open());
        }
    }
    stage.send_oshiro_off("event:/char/oshiro/move_01_0xa_exit");
    stage.wait(1.5).await;
    end_lobby(&stage, false);
}

async fn ended(tween: Rc<Cell<bool>>) {
    while !tween.get() {
        frame().await;
    }
}

fn end_lobby(stage: &Shared, skipped: bool) {
    stage.end();
    {
        let stage = &mut *stage.get();
        stage.light(stage.usual_lighting);
        stage.sparks = false;
        if skipped {
            for door in &mut stage.ghost_doors {
                door.set_shut(false);
            }
            stage.oshiro = None;
        }
        if let Some(limelight) = &mut stage.limelight {
            limelight.is_alone = false;
        }
    }
    stage.set_flag(LOBBY_FLAG);
    stage.set_music("event:/music/lvl3/explore", Some(1));
}

async fn meet_in_hallway(stage: Shared, scene: Cutscene) {
    let (line, event) = if scene == Cutscene::Hallway {
        (Line::HallwayA, "event:/char/oshiro/move_02_03a_exit")
    } else {
        (Line::HallwayB, "event:/char/oshiro/move_03_08a_exit")
    };
    stage.mix_for_oshiro(true);
    stage.begin(scene);
    nested(stage.say(line, &[])).await;
    stage.send_oshiro_off(event);
    stage.wait(1.0).await;
    end_hallway(&stage, scene, false);
}

fn end_hallway(stage: &Shared, scene: Cutscene, skipped: bool) {
    stage.mix_for_oshiro(false);
    stage.end();
    stage.set_flag(if scene == Cutscene::Hallway {
        HALLWAY_FLAG
    } else {
        HALLWAY_2_FLAG
    });
    if skipped {
        stage.get().oshiro = None;
    }
}

/// The guestbook and the diary only have words.
async fn read(stage: Shared, scene: Cutscene, line: Line) {
    stage.begin(scene);
    nested(stage.say(line, &[])).await;
    stage.wait(0.1).await;
    stage.end();
}

async fn read_memo(stage: Shared) {
    stage.begin(Cutscene::Memo);
    let is_new = !stage.get().memo_read;
    if is_new {
        nested(stage.say(Line::MemoOpening, &[])).await;
        stage.wait(0.1).await;
    }
    stage.get().memo = Some(Memo::default());
    nested(show_memo(&stage)).await;
    nested(scroll_memo(&stage)).await;
    nested(put_memo_away(&stage)).await;
    end_memo(&stage);
}

fn end_memo(stage: &Shared) {
    stage.end();
    stage.set_flag(MEMO_FLAG);
    let mut stage = stage.get();
    stage.memo_read = true;
    stage.memo = None;
}

impl Shared {
    fn memo<T>(&self, change: impl FnOnce(&mut Memo) -> T) -> T {
        change(self.get().memo.as_mut().expect("the script has the memo"))
    }
}

async fn show_memo(stage: &Shared) {
    stage.sound("event:/game/03_resort/memo_in", Point::default());
    let step = |progress| {
        let eased = cube_out(progress);
        stage.memo(|memo| {
            memo.position = point(960.0, lerp(1180.0, 390.0, eased));
            memo.alpha = eased;
            memo.rotation = lerp(-0.1, 0.05, eased);
        });
    };
    stage.over(1.0, step).await;
}

/// The memo is three stops long. Cancel, or Confirm at its end, puts it away.
async fn scroll_memo(stage: &Shared) {
    const STOP: f32 = 400.0;
    const LAST: i32 = 2;
    let start = stage.memo(|memo| memo.position.y);
    let mut stop = 0;
    loop {
        let (input, delta) = {
            let stage = stage.get();
            (stage.input, stage.delta)
        };
        if input.cancel {
            break;
        }
        stage.memo(|memo| {
            let target = start - stop as f32 * STOP;
            memo.position.y += (target - memo.position.y) * (1.0 - 0.01_f32.powf(delta));
        });
        if input.up && stop > 0 {
            stop -= 1;
        } else if stop < LAST {
            stop += i32::from(input.down || input.confirm);
        } else if input.confirm {
            break;
        }
        frame().await;
    }
    stage.sound("event:/ui/main/button_lowkey", Point::default());
}

async fn put_memo_away(stage: &Shared) {
    stage.sound("event:/game/03_resort/memo_out", Point::default());
    let (from, tilt) = stage.memo(|memo| {
        memo.closing = true;
        (memo.position, memo.rotation)
    });
    let step = |progress| {
        let eased = cube_in(progress);
        stage.memo(|memo| {
            memo.position = lerp_point(from, point(960.0, -Memo::SIZE.1), eased);
            memo.alpha = 1.0 - eased;
            memo.rotation = tilt + 0.1 * eased;
        });
    };
    stage.over(1.0 / 1.5, step).await;
}

// ---------------------------------------------------------------------------
// The clutter
// ---------------------------------------------------------------------------

/// Oshiro goes back and forth until the player talks to him.
async fn keep_pacing(stage: Shared) {
    for left in [true, false].into_iter().cycle() {
        stage.oshiro(Oshiro::wiggle);
        nested(stage.pace(left)).await;
        while stage.get().pace_timer < 2.266 {
            frame().await;
        }
        stage.get().pace_timer = 0.0;
    }
}

/// Which side of Oshiro the player stands on. It depends on where he waits.
fn clutter_side(tidied: usize) -> i32 {
    if matches!(tidied, 1 | 2) { -1 } else { 1 }
}

async fn discuss_clutter(stage: Shared) {
    let tidied = stage.get().tidied;
    stage.begin(Cutscene::Clutter);
    if clutter_side(tidied) < 0 {
        let beside = stage.oshiro_at().x as i32 - 24;
        nested(stage.walk_to_exactly(beside, false)).await;
        stage.face(Facing::Right);
        stage.oshiro(|oshiro| oshiro.scale.x = -1.0);
    } else {
        let pacing = stage.clone();
        stage.spawn(async move { pacing.pace(false).await });
        let beside = stage.get().home.x as i32 + 24;
        nested(stage.walk_to_exactly(beside, false)).await;
        stage.face(Facing::Left);
        stage.oshiro(|oshiro| oshiro.scale.x = 1.0);
    }
    let requests = [Line::Clutter0, Line::Clutter1, Line::Clutter2];
    if let Some(request) = requests.get(tidied) {
        nested(zoom_on_oshiro(&stage, tidied)).await;
        let cues = &[Cue::Collapse, Cue::PaceLeft, Cue::PaceRight];
        nested(stage.say(*request, cues)).await;
        nested(stage.zoom_back()).await;
        stage.set_flag(DOOR_OPEN_FLAG);
        stage.get().doors_open = true;
        if tidied == 0 {
            stage.set_music("event:/music/lvl3/clean", Some(1));
        }
        let doors = stage.get().unlocked_doors();
        for door in doors {
            nested(unlock(&stage, door)).await;
        }
    } else {
        let bounds = stage.get().bounds;
        let corner = point(bounds.x as f32, bounds.y as f32);
        nested(stage.camera_to(corner, 0.5, cube_in_out)).await;
        nested(stage.zoom_to(90.0, 60.0)).await;
        nested(stage.say(Line::ClutterEnding, &[])).await;
        let above = point(stage.oshiro_at().x, corner.y - 32.0);
        nested(stage.move_oshiro(above)).await;
        stage.sound("event:/char/oshiro/move_05_09b_exit", above);
        nested(stage.zoom_back()).await;
    }
    end_clutter(&stage, false);
}

async fn zoom_on_oshiro(stage: &Shared, tidied: usize) {
    let above = if tidied < 2 { 30.0 } else { 15.0 };
    let (at, camera) = (stage.oshiro_at(), stage.get().camera);
    stage
        .zoom_to(at.x - camera.x, at.y - above - camera.y)
        .await;
}

/// The view goes to a door, which vanishes.
async fn unlock(stage: &Shared, door: usize) {
    let target = {
        let stage = stage.get();
        stage.view_from(stage.ghost_doors[door].position())
    };
    let from = stage.get().camera;
    if distance(from, target) > 8.0 {
        let step = |progress| stage.move_camera(lerp_point(from, target, cube_in_out(progress)));
        stage.over(1.0, step).await;
    } else {
        stage.wait(0.2).await;
    }
    let opens = stage.get().ghost_doors[door].open();
    stage.act(opens);
    stage.over(0.4, |_| stage.move_camera(target)).await;
}

fn end_clutter(stage: &Shared, skipped: bool) {
    stage.end();
    let tidied = stage.get().tidied;
    let turn = {
        let stage = &mut *stage.get();
        let oshiro = stage.oshiro.as_mut();
        oshiro
            .filter(|oshiro| oshiro.animation.plays(&OSHIRO_SIDE))
            .and_then(|oshiro| oshiro.pop(&OSHIRO_IDLE, true))
    };
    if let Some(turn) = turn {
        stage.act(turn);
    }
    let Some(flag) = CLUTTER_FLAGS.get(tidied) else {
        stage.set_flag(FINISHED_FLAG);
        let mut stage = stage.get();
        stage.oshiro = None;
        stage.talker = None;
        return;
    };
    stage.set_flag(DOOR_OPEN_FLAG);
    stage.set_flag(flag);
    if skipped && tidied == 0 {
        stage.set_music("event:/music/lvl3/clean", Some(1));
        stage.oshiro(|oshiro| oshiro.animation.play(&OSHIRO_ON_GROUND));
    }
    let stage = &mut *stage.get();
    stage.doors_open = true;
    stage.asked[tidied] = true;
    for door in stage.unlocked_doors() {
        stage.ghost_doors[door].set_shut(false);
    }
}

async fn chat_about_clutter(stage: Shared) {
    let tidied = stage.get().tidied;
    let line = [Line::Clutter0B, Line::Clutter1B, Line::Clutter2B][tidied];
    let x = stage.oshiro_at().x;
    let side = Some(clutter_side(tidied));
    nested(stage.approach(x, 24, side, true)).await;
    nested(zoom_on_oshiro(&stage, tidied)).await;
    nested(stage.say(line, &[Cue::StandUp])).await;
    nested(stage.zoom_back()).await;
    end_clutter_talk(&stage);
}

fn end_clutter_talk(stage: &Shared) {
    stage.oshiro(|oshiro| oshiro.pop(&OSHIRO_IDLE, false));
    stage.end();
}

/// All clutter of the switch's colour flies into the cabinets.
async fn tidy_up(stage: Shared, color: Clutter) {
    let (event, thump) = color.cleanup();
    let at = stage
        .get()
        .switch
        .as_ref()
        .expect("it was pressed")
        .position;
    stage.act(Action::StartSound {
        voice: Voice::Switch,
        event,
        at,
    });
    let finish = stage.clone();
    stage.spawn(async move {
        finish.wait(thump).await;
        finish.sound("event:/game/03_resort/clutterswitch_finish", at);
    });
    stage.act(Action::StartDummy);
    stage.act(Action::StepMusic);
    let lighting = {
        let stage = &mut *stage.get();
        if let Some(switch) = &mut stage.switch {
            switch.animation.play(&SWITCH_BREAK);
        }
        stage.lighting_add -= 0.05;
        let add = Action::SetLightingAdd(stage.lighting_add);
        stage.actions.push(add);
        stage.lighting
    };
    const BRIGHT: f32 = 0.05;
    stage.tween(2.0, move |stage, progress| {
        stage
            .get()
            .light(lerp(lighting, BRIGHT, sine_in_out(progress)));
    });
    let dim = stage.clone();
    stage.spawn(async move {
        dim.wait(3.0).await;
        dim.tween(2.0, |stage, progress| {
            let stage = &mut *stage.get();
            let eased = sine_in_out(progress);
            stage.light(lerp(BRIGHT, BASE_LIGHTING + stage.lighting_add, eased));
            if let Some(switch) = &mut stage.switch {
                let radius = |from, to| lerp(from, to, eased).round();
                switch.light = (radius(64.0, 24.0), radius(128.0, 48.0));
            }
        });
    });

    let pieces = {
        let stage = &mut *stage.get();
        for base in &mut stage.bases {
            base.block.solid &= base.color != color;
        }
        let pieces = stage.pieces.iter_mut();
        pieces
            .filter(|piece| piece.visible && piece.color == color)
            .map(|piece| {
                piece.visible = false;
                let (x, y) = (piece.size.0 / 2.0, piece.size.1 / 2.0 + piece.float);
                (shifted(piece.position, x, y), piece.frame)
            })
            .collect::<Vec<_>>()
    };
    for (position, frame) in pieces {
        let delay = stage.get().random.next() * 0.5;
        stage.fly(color, frame, position, true, delay);
    }
    stage.wait(1.5).await;
    stage.act(Action::EndDummy);

    // More of it comes from beyond the view.
    let middle = shifted(at, 16.0, 0.0);
    for _ in 0..25 {
        for _ in 0..5 {
            let (turn, frame) = {
                let stage = &mut *stage.get();
                let turn = stage.random.next() * TAU;
                (turn, stage.random.below(stage.frames[color as usize]))
            };
            let from = shifted(middle, turn.cos() * 320.0, turn.sin() * 320.0);
            stage.fly(color, frame, from, false, 0.0);
        }
        stage.shake(0.3);
        stage.wait(0.05).await;
    }
    stage.wait(1.5).await;
    close_cabinets(&stage).await;
}

async fn close_cabinets(stage: &Shared) {
    // By rows, from left to right.
    stage.get().cabinets.sort_by(|a, b| {
        let (a, b) = (a.position, b.position);
        if (a.y - b.y).abs() < 24.0 {
            a.x.total_cmp(&b.x)
        } else {
            a.y.total_cmp(&b.y)
        }
    });
    let count = stage.get().cabinets.len();
    for index in 0..count {
        {
            let cabinet = &mut stage.get().cabinets[index];
            cabinet.animation.play(&CABINET_CLOSE);
            cabinet.open = false;
        }
        if index % 3 == 0 {
            stage.wait(0.1).await;
        }
    }
}

impl Shared {
    /// Sends an image to a cabinet after `delay` seconds.
    fn fly(&self, color: Clutter, image: usize, from: Point, shakes: bool, delay: f32) {
        let slot = {
            let stage = &mut *self.get();
            stage.flyers.push(Some(Flyer {
                position: from,
                color,
                frame: image,
                scale: 1.0,
            }));
            stage.flyers.len() - 1
        };
        let stage = self.clone();
        self.spawn(async move { fly_to_cabinet(stage, slot, from, shakes, delay).await });
    }
}

async fn fly_to_cabinet(stage: Shared, slot: usize, from: Point, shakes: bool, delay: f32) {
    stage.wait(delay).await;
    let place = move |stage: &mut Stage, position: Point, scale: f32| {
        if let Some(flyer) = &mut stage.flyers[slot] {
            flyer.position = position;
            flyer.scale = scale;
        }
    };
    let (cabinet, to, control) = {
        let stage = &mut *stage.get();
        let random = &mut stage.random;
        let cabinet = random.below(stage.cabinets.len());
        let inside = shifted(stage.cabinets[cabinet].position, 8.0, 8.0);
        let (x, y) = (random.below(16) as f32 - 8.0, random.below(4) as f32 - 2.0);
        let to = shifted(inside, x, y);
        let way = angle(from, to) + PI / 2.0;
        let bend = (distance(from, to) / 4.0 + random.next() * 40.0) * random.side();
        let middle = lerp_point(from, to, 0.5);
        let control = shifted(middle, way.cos() * bend, way.sin() * bend);
        (cabinet, to, control)
    };
    if shakes {
        let step = |_| {
            let stage = &mut *stage.get();
            let offset = stage.random.shake();
            place(stage, shifted(from, offset.x, offset.y), 1.0);
        };
        stage.over(0.25, step).await;
    }
    let step = |progress: f32| {
        let position = curve(from, to, control, cube_in_out(progress));
        let trails = {
            let stage = &mut *stage.get();
            place(stage, position, cube_in_out(1.0 - progress * 0.5));
            let cabinet = &mut stage.cabinets[cabinet];
            if progress > 0.5 && !cabinet.open {
                cabinet.open = true;
                cabinet.animation.play(&CABINET_OPEN);
            }
            calc::scene_interval(stage.clock, stage.delta, 0.25)
        };
        if trails {
            stage.emit(Particle::ClutterFly, 1, position, Point::default(), None);
        }
    };
    stage.over(1.0, step).await;
    stage.get().flyers[slot] = None;
}

// ---------------------------------------------------------------------------
// Theo
// ---------------------------------------------------------------------------

async fn meet_theo(stage: Shared) {
    stage.begin(Cutscene::TheoEscape);
    let x = stage.theo(|theo| theo.position.x);
    nested(stage.walk_to(x - 64.0)).await;
    stage.face(Facing::Right);
    nested(stage.zoom_to(240.0, 135.0)).await;
    let line = {
        let stage = stage.get();
        match (stage.met_theo, stage.theo_knows_name) {
            (false, _) => Line::TheoNeverMet,
            (true, false) => Line::TheoUnnamed,
            (true, true) => Line::TheoIntro,
        }
    };
    let cues = &[
        Cue::LeaveVent,
        Cue::GoToVent,
        Cue::RemoveVent,
        Cue::GivePhone,
    ];
    nested(stage.say(line, cues)).await;
    stage.theo(|theo| theo.scale.x = 1.0);
    stage.wait(0.2).await;
    stage.theo(|theo| theo.animation.play(&THEO_WALK));
    // The vent is in the wall that he stood at before. He stops two whole
    // pixels short of it.
    let wall = stage.get().vent_x;
    while stage.theo(|theo| theo.position.x.floor()) <= wall - 2.0 {
        frame().await;
        let step = Theo::SPEED * stage.delta();
        stage.theo(|theo| theo.position.x += step);
    }
    stage.theo(|theo| theo.animation.play(&THEO_IDLE));
    stage.wait(0.2).await;
    let at = stage.theo(|theo| {
        theo.animation.play(&THEO_DUCK);
        theo.position
    });
    stage.sound("event:/char/theo/resort_standtocrawl", at);
    stage.wait(0.5).await;
    stage.set_flag(THEO_FLAG);
    {
        let stage = &mut *stage.get();
        stage.backwards = false;
        stage.actions.push(Action::EndDummy);
        stage.crawl_out();
    }
    nested(stage.zoom_back()).await;
    end_theo_escape(&stage, false);
}

fn end_theo_escape(stage: &Shared, skipped: bool) {
    stage.end();
    stage.set_flag(THEO_FLAG);
    stage.act(Action::SetSaveFlag(MET_THEO));
    stage.act(Action::SetSaveFlag(THEO_KNOWS_NAME));
    if skipped {
        let stage = &mut *stage.get();
        let start = stage.vent_x;
        if let Some(theo) = &mut stage.theo {
            theo.position.x = start;
        }
        stage.crawl_out();
        stage.grate = None;
    }
}

/// Theo drops out of the vent as the player comes by.
async fn appear_in_vent(stage: Shared) {
    let at = stage.theo(|theo| theo.position);
    loop {
        frame().await;
        let body = stage.body();
        if !body.dead && body.x > at.x - 32.0 {
            break;
        }
    }
    stage.sound("event:/char/theo/resort_ceilingvent_hey", at);
    stage.emit(Particle::VentDust, 24, at, point(6.0, 0.0), None);
    let falls = stage.get().grate.as_mut().map(Grate::fall);
    falls.into_iter().for_each(|action| stage.act(action));
    let step = |progress| {
        stage.theo(|theo| {
            theo.visible = true;
            theo.offset.y = lerp(Theo::IN_VENT, Theo::OUT_OF_VENT, cube_out(progress));
        });
    };
    stage.over_late(0.5, step).await;
    stage.set_flag(VENTS_APPEARED_FLAG);
    stage.get().show_theo_in_vent();
}

async fn talk_through_vent(stage: Shared) {
    let at = stage.theo(|theo| theo.position);
    // He faces that way already.
    nested(stage.approach(at.x, 10, Some(-1), false)).await;
    stage.pose("lookUp");
    let bounds = stage.get().bounds;
    let corner = point((bounds.x + bounds.width - 320) as f32, bounds.y as f32);
    nested(stage.camera_to(corner, 0.5, cube_in_out)).await;
    nested(stage.zoom_to(240.0, 70.0)).await;
    nested(stage.say(Line::TheoVents, &[])).await;
    nested(leave_through_vent(&stage, at)).await;
    stage.wait(0.25).await;
    nested(stage.zoom_back()).await;
    end_vent_talk(&stage);
}

async fn leave_through_vent(stage: &Shared, at: Point) {
    stage.sound("event:/char/theo/resort_ceilingvent_seeya", at);
    let step = |progress| {
        stage.emit(Particle::VentDust, 1, at, point(6.0, 0.0), None);
        stage.theo(|theo| {
            theo.offset.y = lerp(Theo::OUT_OF_VENT, Theo::IN_VENT, back_in(progress));
        });
    };
    stage.over_late(0.5, step).await;
}

fn end_vent_talk(stage: &Shared) {
    stage.end();
    stage.set_flag(VENTS_TALKED_FLAG);
    let mut stage = stage.get();
    stage.theo = None;
    stage.talker = None;
}

// ---------------------------------------------------------------------------
// The breakdown and the suite
// ---------------------------------------------------------------------------

async fn break_down(stage: Shared) {
    stage.begin(Cutscene::Breakdown);
    let x = stage.body().x - 64.0;
    let walk = stage.clone();
    stage.spawn(async move { walk.walk_to(x).await });
    let (home, left) = {
        let stage = &mut *stage.get();
        let home = stage.oshiro.as_ref().expect("he breaks down").position;
        stage.home = home;
        stage.random.shuffle(&mut stage.creatures);
        let near = |creature: &Creature| distance(creature.home, home) < 128.0;
        stage.creatures.retain(near);
        for creature in &mut stage.creatures {
            creature.visible = false;
        }
        (home, stage.bounds.x as f32)
    };
    nested(pan_to(&stage, left)).await;
    stage.wait(0.2).await;
    nested(stage.zoom_to(100.0, 120.0)).await;
    let cues = &[Cue::WalkLeft, Cue::WalkRight, Cue::FirstDust, Cue::MoreDust];
    nested(stage.say(Line::Breakdown, cues)).await;
    let leaving = stage.clone();
    stage.spawn(async move { leaving.move_oshiro(point(left - 64.0, home.y)).await });
    stage.sound("event:/char/oshiro/move_06_04d_exit", stage.oshiro_at());
    stage.wait(0.25).await;
    let to = stage.get().camera_target().x;
    nested(pan_to(&stage, to)).await;
    end_breakdown(&stage, false);
}

async fn pan_to(stage: &Shared, x: f32) {
    let from = stage.get().camera;
    let step = |progress| {
        stage.move_camera(point(lerp(from.x, x, cube_in_out(progress)), from.y));
    };
    stage.over(1.0, step).await;
}

/// How many creatures come in the first burst.
const FIRST_DUST: usize = 4;

async fn burst_into_dust(stage: &Shared, first: bool) {
    let at = stage.oshiro_at();
    let creatures = if first {
        stage.sound("event:/game/03_resort/sequence_oshirofluff_pt1", at);
        stage.oshiro(|oshiro| {
            oshiro.expressive = false;
            oshiro.animation.play(&OSHIRO_FALL);
        });
        stage.sound("event:/char/oshiro/chat_collapse", at);
        stage.get().anxiety_origin = point(0.5, 0.5);
        0..FIRST_DUST
    } else {
        stage.sound("event:/game/03_resort/sequence_oshirofluff_pt2", at);
        FIRST_DUST..stage.get().creatures.len()
    };
    for index in creatures {
        let creature = stage.clone();
        stage.spawn(async move { fling_creature(creature, index).await });
        {
            let stage = &mut *stage.get();
            stage.anxiety = 0.1 + stage.random.next() * 0.1;
        }
        let pauses = index % 4 == 0;
        if pauses || !first {
            stage.shake(0.3);
        }
        stage.wait(if pauses { 0.4 } else { 0.1 }).await;
    }
}

/// A dust creature flies out of Oshiro to its place in the room.
async fn fling_creature(stage: Shared, index: usize) {
    let from = shifted(stage.oshiro_at(), 0.0, -12.0);
    let (to, control) = {
        let stage = &mut *stage.get();
        let to = stage.creatures[index].home;
        let bend = stage.random.next() * 60.0 - 30.0;
        (to, shifted(lerp_point(from, to, 0.5), 0.0, bend))
    };
    let step = |progress| {
        let position = curve(from, to, control, cube_out(progress));
        let trails = {
            let stage = &mut *stage.get();
            let creature = &mut stage.creatures[index];
            creature.scale = 0.5 + progress * 0.5;
            creature.position = position;
            creature.visible = true;
            calc::scene_interval(stage.clock, stage.delta, 0.02)
        };
        if trails {
            stage.emit(Particle::DustMove, 1, position, point(4.0, 4.0), None);
        }
    };
    stage.over_late(1.0, step).await;
}

fn end_breakdown(stage: &Shared, skipped: bool) {
    stage.end();
    stage.set_flag(BREAKDOWN_FLAG);
    let stage = &mut *stage.get();
    if skipped {
        stage.settles = Some((stage.bounds.x + 200, Way::Down));
        for creature in &mut stage.creatures {
            creature.visible = true;
            creature.scale = 1.0;
            creature.position = creature.home;
        }
    }
    stage.snaps_camera = true;
    stage.oshiro = None;
}

async fn visit_suite(stage: Shared) {
    stage.act(Action::PlayMusic(None));
    stage.wait(0.4).await;
    stage.begin(Cutscene::Suite);
    let x = stage.oshiro_at().x + 32.0;
    let walk = stage.clone();
    stage.spawn(async move { walk.walk_to(x).await });
    stage.wait(1.0).await;
    stage.act(Action::PlayMusic(Some("event:/music/lvl3/oshiro_theme")));
    let cues = &[
        Cue::ShadowAppears,
        Cue::ShadowBreaksOut,
        Cue::ShadowLeaves,
        Cue::Wander,
        Cue::Console,
        Cue::JumpBack,
        Cue::CollapseInSuite,
        Cue::Pause,
    ];
    nested(stage.say(Line::Suite, cues)).await;
    let her = stage.badeline(|her| her.position);
    stage.sound("event:/game/03_resort/suite_bad_exittop", her);
    let above = point(her.x, (stage.get().bounds.y - 32) as f32);
    nested(stage.float_to(in_room, above)).await;
    stage.get().badeline = None;
    while stage.get().lighting != BASE_LIGHTING {
        {
            let stage = &mut *stage.get();
            stage.light(approach(stage.lighting, BASE_LIGHTING, stage.delta * 0.5));
        }
        frame().await;
    }
    end_suite(&stage, false);
}

fn end_suite(stage: &Shared, skipped: bool) {
    stage.end();
    stage.set_flag(SUITE_FLAG);
    {
        let stage = &mut *stage.get();
        if skipped {
            stage.badeline = None;
            if let Some(mirror) = &mut stage.mirror {
                mirror.badeline = None;
                mirror.smashed = true;
                mirror.shards = true;
            }
            stage.opening = Some(Opening::Skipped);
            if let Some(oshiro) = &mut stage.oshiro {
                oshiro.animation.play(&OSHIRO_ON_GROUND);
            }
        }
        if let Some(talker) = &mut stage.talker {
            talker.enabled = true;
        }
        stage.light(BASE_LIGHTING);
    }
    stage.play_suite_music();
}

impl Shared {
    fn play_suite_music(&self) {
        if self.get().a_side {
            self.set_music("event:/music/lvl2/evil_madeline", None);
        }
    }
}

/// Badeline walks into the mirror. Places in it count from its top left.
async fn appear_in_mirror(stage: &Shared) {
    let (width, height) = Mirror::SIZE;
    let at = stage
        .get()
        .mirror
        .as_ref()
        .expect("she comes in it")
        .position;
    // The mirror moves before the player does, so its scripts are early ones.
    let walk = stage.clone();
    let walks = async move {
        {
            let mut stage = walk.get();
            let mirror = stage.mirror.as_mut().expect("the suite has a mirror");
            mirror.badeline = Some(Double::new(point(width + 8.0, height)));
        }
        frame().await;
        walk.shadow(|her| {
            her.floatness = 0.0;
            her.moves.play("walk");
        });
        while walk.shadow(|her| her.position.x) != width / 2.0 {
            let step = walk.delta() * WALK_SPEED;
            walk.shadow(|her| her.position.x = approach(her.position.x, width / 2.0, step));
            frame().await;
        }
        walk.shadow(|her| her.moves.play("idle"));
    };
    let dim = stage.clone();
    let dims = async move {
        const DIM: f32 = 0.35;
        while dim.get().lighting != DIM {
            {
                let stage = &mut *dim.get();
                stage.light(approach(stage.lighting, DIM, stage.delta * 0.1));
            }
            frame().await;
        }
    };
    stage
        .get()
        .early
        .extend([Box::pin(walks) as Script, Box::pin(dims)]);
    stage.play_suite_music();
    stage.sound("event:/game/03_resort/suite_bad_intro", at);
    let from = stage.get().zoom.focus;
    let to = point(216.0, 110.0);
    let step = |progress| stage.get().zoom.focus = lerp_point(from, to, sine_in_out(progress));
    stage.over(0.5, step).await;
    frame().await;
}

async fn break_out_of_mirror(stage: &Shared) {
    let at = stage.get().mirror.as_ref().expect("she is in it").position;
    stage.sound("event:/game/03_resort/suite_bad_mirrorbreak", at);
    nested(smash_mirror(stage, at)).await;
    stage.get().badeline = Some(Double::new(shifted(at, 0.0, -8.0)));
    stage.wait(1.2).await;
    let oshiro = stage.oshiro(|oshiro| {
        oshiro.scale.x = 1.0;
        oshiro.position
    });
    nested(stage.float_to(in_room, shifted(oshiro, 32.0, -24.0))).await;
}

async fn smash_mirror(stage: &Shared, at: Point) {
    let (width, height) = Mirror::SIZE;
    let front = point(width / 2.0, height - 8.0);
    nested(stage.float_to(in_mirror, front)).await;
    let mirror = |change: &mut dyn FnMut(&mut Mirror)| {
        stage.get().mirror.as_mut().into_iter().for_each(change);
    };
    mirror(&mut |mirror| mirror.glass = Some(Animation::new(&GLASS_BREAK)));
    loop {
        let step = stage.delta() * 2.0;
        let (mut breaks, mut cracks) = (false, false);
        mirror(&mut |mirror| {
            let glass = mirror.glass.as_ref().expect("it is breaking");
            breaks = glass.plays(&GLASS_BREAK);
            cracks = breaks && glass.frame == 7;
            if breaks {
                mirror.shine_alpha = approach(mirror.shine_alpha, 1.0, step);
                mirror.alpha = approach(mirror.alpha, 1.0, step);
            }
        });
        if !breaks {
            break;
        }
        if cracks {
            stage.shake(0.3);
        }
        frame().await;
    }
    stage.shake(0.3);
    let (width, height) = Mirror::GLASS;
    for column in 0..(width / 8.0).ceil() as i32 {
        for row in 0..(height / 8.0).ceil() as i32 {
            let (x, y) = (column as f32 * 8.0 - width / 2.0, row as f32 * 8.0 - height);
            let falls = stage.get().random.below(2) == 0;
            if falls {
                let shard = shifted(at, x + 4.0, y + 4.0);
                let spread = point(8.0, 8.0);
                stage.emit(Particle::Shatter, 2, shard, spread, Some(y.atan2(x)));
            }
        }
    }
    mirror(&mut |mirror| {
        mirror.shards = true;
        mirror.badeline = None;
    });
}

async fn break_ceiling(stage: &Shared) {
    nested(stage.zoom_back()).await;
    let her = stage.badeline(|her| her.position);
    stage.sound("event:/game/03_resort/suite_bad_movestageleft", her);
    let x = (stage.get().bounds.x + 96) as f32;
    let below = point(x, her.y - 16.0);
    nested(async {
        stage.float_to(in_room, below).await;
        stage.badeline(|her| her.facing = Facing::Right);
    })
    .await;
    stage.face(Facing::Left);
    stage.wait(0.25).await;
    stage.sound("event:/game/03_resort/suite_bad_ceilingbreak", below);
    stage.act(shake((0.0, -1.0), 0.3));
    nested(ram_ceiling(stage, below)).await;
    stage.wait(0.8).await;
}

async fn ram_ceiling(stage: &Shared, from: Point) {
    stage.burst(from, 1.0);
    stage.badeline(|her| her.moves.play("dreamDashLoop"));
    let to = shifted(from, 0.0, -32.0);
    let step = |progress| {
        stage.badeline(|her| her.position = lerp_point(from, to, cube_out(progress)));
    };
    stage.over(1.0 / 6.0, step).await;
    stage.get().opening = Some(Opening::Smashed);
    stage.badeline(|her| her.moves.play("idle"));
    let step = |progress| {
        stage.badeline(|her| her.position = lerp_point(to, from, cube_out(progress)));
    };
    stage.over(0.25, step).await;
    stage.badeline(|her| her.moves.play("fallSlow"));
}

/// The player looks around the suite.
async fn wander(stage: &Shared) {
    let x = stage.oshiro_at().x as i32;
    stage.wait(0.5).await;
    stage.face(Facing::Right);
    stage.wait(0.1).await;
    nested(stage.walk_to_exactly(x + 48, false)).await;
    stage.wait(1.0).await;
    stage.face(Facing::Left);
    stage.wait(0.2).await;
    nested(stage.walk_to_exactly(x - 32, false)).await;
    stage.wait(0.1).await;
    stage.oshiro(|oshiro| oshiro.scale.x = -1.0);
    stage.wait(0.2).await;
    stage.pose("lookUp");
    stage.wait(1.0).await;
    stage.act(Action::PlayerAnimation(None));
    stage.wait(0.4).await;
    stage.face(Facing::Right);
    stage.wait(0.2).await;
    nested(stage.walk_to_exactly(x - 24, false)).await;
    stage.wait(0.5).await;
    nested(stage.zoom_to(190.0, 110.0)).await;
}

/// What he has to say as he lies there, in turn.
const SAD_LINES: [Line; 7] = [
    Line::Sad0,
    Line::Sad1,
    Line::Sad2,
    Line::Sad3,
    Line::Sad4,
    Line::Sad5,
    Line::Sad6,
];

async fn talk_in_suite(stage: Shared) {
    let line = SAD_LINES[stage.get().sad_talks];
    let x = stage.oshiro_at().x;
    nested(stage.approach(x, 12, None, false)).await;
    nested(stage.say(line, &[])).await;
    frame().await;
    stage.act(Action::EndDummy);
    frame().await;
    frame().await;
    end_suite_talk(&stage);
}

fn end_suite_talk(stage: &Shared) {
    stage.end();
    let stage = &mut *stage.get();
    // The first is for the first talk alone.
    stage.sad_talks = (stage.sad_talks % (SAD_LINES.len() - 1)) + 1;
    let count = Action::SetCounter(SAD_COUNTER, stage.sad_talks as i32);
    stage.actions.push(count);
}

// ---------------------------------------------------------------------------
// The roof
// ---------------------------------------------------------------------------

/// How far the boss's images are above Oshiro's own.
const BOSS_RISE: f32 = (Boss::JUSTIFY.1 - 0.667) * 96.0;

async fn start_chase(stage: Shared) {
    stage.begin(Cutscene::Rooftop);
    while !stage.body().on_ground || stage.body().speed.y < 0.0 {
        frame().await;
    }
    stage.wait(0.6).await;
    let bounds = stage.get().bounds;
    let bottom = (bounds.y + bounds.height) as f32;
    let mut her = Double::new(point(stage.oshiro_at().x - 40.0, bottom - 60.0));
    her.facing = Facing::Right;
    stage.sound("event:/char/badeline/appear", her.position);
    stage.puff(her.center());
    stage.get().badeline = Some(her);
    stage.wait(0.1).await;
    stage.face(Facing::Left);
    let cues = &[
        Cue::WalkAway,
        Cue::TurnAround,
        Cue::OshiroEnters,
        Cue::OshiroAngers,
    ];
    nested(stage.say(Line::StartChase, cues)).await;
    nested(transform(&stage)).await;
    let calm = stage.clone();
    stage.spawn(async move { calm_down(calm).await });
    nested(stage.zoom_back()).await;
    stage.wait(0.25).await;
    end_rooftop(&stage, false);
}

impl Stage {
    /// Where the player stands as the chase starts.
    fn chase_x(&self) -> i32 {
        self.bounds.x + 170
    }

    fn boss_spawn(&self) -> Point {
        let x = self.oshiro.as_ref().expect("he is on the roof").position.x;
        point(x, (self.bounds.y + self.bounds.height - 40) as f32)
    }
}

async fn walk_away(stage: &Shared) {
    let x = stage.get().chase_x() as f32;
    let walk = stage.clone();
    stage.spawn(async move { walk.walk_to(x).await });
    stage.wait(0.2).await;
    let her = stage.badeline(|her| her.position);
    stage.sound("event:/game/03_resort/suite_bad_moveroof", her);
    let float = stage.clone();
    stage.spawn(async move { float.float_to(in_room, shifted(her, 80.0, 30.0)).await });
    frame().await;
}

async fn enter_oshiro(stage: &Shared) {
    stage.wait(0.3).await;
    let target = shifted(stage.get().boss_spawn(), 0.0, -BOSS_RISE);
    stage.oshiro(|oshiro| {
        oshiro.visible = true;
        oshiro.scale.x = 1.0;
    });
    let enter = stage.clone();
    stage.spawn(async move { enter.move_oshiro(target).await });
    stage.sound("event:/char/oshiro/move_07_roof00_enter", stage.oshiro_at());
    let from = stage.get().zoom.focus.x;
    let step = |progress| stage.get().zoom.focus.x = lerp(from, 126.0, cube_in_out(progress));
    stage.over(0.7, step).await;
    stage.wait(0.3).await;
    stage.face(Facing::Left);
    stage.wait(0.1).await;
    stage.badeline(|her| her.facing = Facing::Left);
}

async fn anger_oshiro(stage: &Shared) {
    stage.wait(0.1).await;
    let (at, middle) = stage.badeline(|her| (her.position, her.center()));
    stage.sound("event:/char/badeline/disappear", at);
    stage.puff(middle);
    stage.get().badeline = None;
    stage.wait(0.8).await;
    let at = stage.oshiro(|oshiro| {
        let at = oshiro.position;
        oshiro.changed = true;
        oshiro.animation.play(&BOSS_TRANSFORM);
        oshiro.position.y += BOSS_RISE;
        at
    });
    stage.sound("event:/char/oshiro/boss_transform_begin", at);
    stage.wait(1.0).await;
}

async fn transform(stage: &Shared) {
    stage.wait(0.2).await;
    let at = stage.oshiro(|oshiro| {
        oshiro.animation.play(&BOSS_BURST);
        oshiro.position
    });
    stage.sound("event:/char/oshiro/boss_transform_burst", at);
    stage.shake(0.5);
    stage.set_music("event:/music/lvl3/oshiro_chase", None);
    stage.get().anxiety_origin = point(0.5, 0.5);
    while stage.get().unease < 0.5 {
        {
            let stage = &mut *stage.get();
            stage.unease = approach(stage.unease, 0.5, stage.delta * 0.5);
        }
        frame().await;
    }
    stage.wait(0.25).await;
}

async fn calm_down(stage: Shared) {
    let (from, to) = {
        let stage = stage.get();
        (stage.camera, stage.camera_target())
    };
    let step = |progress| {
        let stage = &mut *stage.get();
        stage.unease = approach(stage.unease, 0.0, stage.delta * 4.0);
        stage.move_camera(lerp_point(from, to, cube_in_out(progress)));
    };
    stage.over(0.5, step).await;
}

fn end_rooftop(stage: &Shared, skipped: bool) {
    if skipped {
        stage.set_music("event:/music/lvl3/oshiro_chase", None);
    }
    stage.act(Action::SetSpeed(vec2(stage.body().speed.x, 0.0)));
    stage.end();
    let respawn = {
        let stage = &mut *stage.get();
        stage.unease = 0.0;
        stage.flicker = 0.0;
        stage.anxiety = 0.0;
        stage.badeline = None;
        stage.settles = Some((stage.chase_x(), Way::Up));
        stage.snaps_camera = true;
        stage.boss_to_come = Some(Boss::new(stage.boss_spawn(), true));
        stage.oshiro = None;
        point(stage.chase_x() as f32, (stage.bounds.y + 160) as f32)
    };
    stage.act(Action::SetRespawn(respawn));
    stage.set_flag(ROOF_FLAG);
}

async fn end_chapter(stage: Shared) {
    stage.begin(Cutscene::Ending);
    let (roof, width) = stage.roof(|roof| (roof.position, roof.width));
    let run = stage.clone();
    stage.spawn(async move { run.run_to(roof.x + width - 32.0, "runFast").await });
    frame().await;
    stage.wait(0.5).await;
    let ghost = stage.clone();
    stage.spawn(async move { ghost.move_boss(shifted(roof, 40.0, -12.0)).await });
    stage.wait(1.0).await;
    stage.act(Action::PlayerAnimation(None));
    nested(stage.zoom_to(130.0, 60.0)).await;
    stage.face(Facing::Left);
    stage.wait(0.5).await;
    nested(stage.say(Line::ChaseEnd, &[Cue::Smash])).await;
    nested(smash_roof(&stage, 0.5, true)).await;
    stage.act(Action::PlayMusic(None));
    strike(&stage).await;
    fall_off_roof(&stage).await;
    part_ways(&stage).await;

    // The player runs on while the black closes in.
    let run = stage.clone();
    stage.get().early.push(Box::pin(async move {
        run.wait(0.75).await;
        let x = run.body().x + 128.0;
        frame().await;
        // For one tick they start to run. Then their legs follow their speed.
        let walk = run.clone();
        run.get().early.push(Box::pin(async move {
            walk.act(Action::PlayerAnimation(None));
        }));
        run.run_to(x, "runSlow").await;
    }));
    stage.act(Action::StopSound(Voice::Slam));
    {
        let stage = &mut *stage.get();
        stage.cutscene = None;
        stage.leaving = true;
    }
    stage.sound("event:/game/general/spotlight_outro", Point::default());
    // The black first closes in on the next tick.
    frame().await;
    stage.get().wipe = Some(Wipe {
        percent: 0.0,
        seconds: 1.8,
        closing: true,
        focus: Some(point(192.0, 120.0)),
    });
    stage.wipe_done().await;
    frame().await;
    stage.act(Action::LeaveChapter);
}

impl Shared {
    async fn move_boss(&self, target: Point) {
        let target = shifted(target, 0.0, -Boss::RADIUS);
        self.boss(|boss| {
            boss.enter(Mode::Directed);
            boss.collides = false;
        });
        while self.boss(|boss| boss.position) != target {
            let step = 64.0 * self.delta();
            self.boss(|boss| boss.position = approach_point(boss.position, target, step));
            frame().await;
        }
    }

    /// Runs `change` on angry Oshiro, whom the last room always has.
    fn boss<T>(&self, change: impl FnOnce(&mut Boss) -> T) -> T {
        change(self.get().boss.as_mut().expect("he followed the player"))
    }
}

/// Oshiro rises, and slams down on the roof.
async fn smash_roof(stage: &Shared, pause: f32, is_last: bool) {
    let at = stage.boss(|boss| boss.position);
    stage.act(Action::StartSound {
        voice: Voice::Slam,
        event: if is_last {
            "event:/char/oshiro/boss_slam_final"
        } else {
            "event:/char/oshiro/boss_slam_first"
        },
        at,
    });
    let (top, ground) = (at.y - 32.0, at.y + 20.0);
    let glide = |from: f32, to: f32| {
        move |progress: f32| {
            stage.boss(|boss| boss.position.y = lerp(from, to, cube_out(progress)));
        }
    };
    stage.over(0.5, glide(at.y, top)).await;
    stage.wait(pause).await;
    stage.over(0.125, glide(top, ground)).await;
    stage.boss(Boss::squish);
    stage.shake(0.5);
    stage.roof(|roof| roof.shaking = 0.5);
    if is_last {
        stage.boss(|boss| boss.position.y = (ground + at.y) / 2.0);
    } else {
        stage.over(0.0625, glide(ground, at.y)).await;
    }
    stage.pose("shaking");
    let (blow, middles) = stage.roof(|roof| {
        roof.blows += 1;
        let tiles = roof.tiles.iter();
        let middles: Vec<f32> = tiles.map(|tile| roof.position.x + tile.offset.x).collect();
        (roof.blows, middles)
    });
    for (tile, middle) in middles.into_iter().enumerate().skip(1) {
        let delay = (middle - at.x).abs() * 0.001;
        let sway = wobble_tile(stage.clone(), tile, delay, blow, is_last);
        stage.get().sways.push(Box::pin(sway));
    }
    if !is_last {
        stage.wait(0.5).await;
    }
}

async fn wobble_tile(stage: Shared, index: usize, delay: f32, blow: u32, falls: bool) {
    // From wherever an earlier blow left it.
    let rest = stage.roof(|roof| roof.tiles[index].offset.y);
    stage.wait(delay).await;
    if stage.roof(|roof| roof.blows) != blow {
        return;
    }
    let at = stage.roof(|roof| {
        let offset = roof.tiles[index].offset;
        shifted(roof.position, offset.x, offset.y)
    });
    for side in [-4.0, 4.0] {
        let y = stage.get().random.below(8) as f32;
        let at = shifted(at, side, y);
        stage.act(Action::Debris { at, tile: '9' });
    }
    // The player bobs with the tile that they stand on.
    let sway = |by: f32| {
        let stage = &mut *stage.get();
        let roof = stage.roof.as_mut().expect("the script has a roof");
        roof.tiles[index].offset.y = rest + by;
        if stage.body.is_some_and(|body| (at.x - body.x).abs() < 16.0) {
            stage.player_bob = by;
        }
    };
    if !falls {
        let (mut turn, mut reach) = (0.0_f32, 5.0);
        while stage.roof(|roof| roof.blows) == blow {
            let delta = stage.delta();
            turn += delta * 16.0;
            reach = approach(reach, 1.0, delta * 5.0);
            sway(turn.sin() * reach);
            frame().await;
        }
        return;
    }
    while !stage.roof(|roof| roof.falling) {
        let by = stage.get().random.below(2) as f32;
        sway(by);
        stage.wait(0.01).await;
    }
    let (mut speed, spin, phase) = {
        let stage = &mut *stage.get();
        let random = &mut stage.random;
        let snapped = [
            "decals/3-resort/roofCenter_snapped_a",
            "decals/3-resort/roofCenter_snapped_b",
            "decals/3-resort/roofCenter_snapped_c",
        ][random.below(3)];
        let roof = stage.roof.as_mut().expect("the script has a roof");
        roof.tiles[index].image = snapped;
        roof.block.solid = false;
        let spin = random.next();
        let speed = point(random.next() * 48.0 - 24.0, -80.0 - random.next() * 80.0);
        (speed, spin, random.next())
    };
    let mut time = 0.0;
    while time < 4.0 {
        let dust = {
            let stage = &mut *stage.get();
            let delta = stage.delta;
            let roof = stage.roof.as_mut().expect("the script has a roof");
            let tile = &mut roof.tiles[index];
            tile.offset = shifted(tile.offset, speed.x * delta, speed.y * delta);
            tile.rotation += spin * cube_in(time);
            speed.x = approach(speed.x, 0.0, delta * 200.0);
            speed.y += 600.0 * delta;
            time += delta;
            calc::scene_interval_from(stage.clock, delta, 0.1, phase)
                .then(|| shifted(roof.position, tile.offset.x, tile.offset.y))
        };
        if let Some(dust) = dust {
            let spread = point(4.0, 0.0);
            stage.emit(Particle::Dust, 1, dust, spread, Some(-PI / 2.0));
        }
        frame().await;
    }
    stage.get().player_bob = 0.0;
}

/// Lightning strikes angry Oshiro and the roof gives way.
async fn strike(stage: &Shared) {
    let ghost = stage.boss(|boss| boss.position);
    let from = shifted(ghost, 140.0, -100.0);
    {
        let stage = &mut *stage.get();
        stage.night = 1.0;
        stage.pace = 0.0;
        stage.bolt = Some(Bolt {
            position: from,
            rotation: angle(from, shifted(ghost, 0.0, 10.0)),
            animation: Animation::new(&LIGHTNING),
        });
    }
    frame().await;
    stage.act(Action::Effect(Effect::Freeze(0.3)));
    frame().await;
    stage.shake(0.3);
    stage.wait(0.2).await;
    stage.get().pace = 1.0;
    stage.act(Action::Flash);
    stage.boss(|boss| boss.animation = Animation::new(&BOSS_CALM_DOWN));
    stage.act(Action::Gravity(false));
    stage.pose("fall");
    stage.roof(|roof| roof.falling = true);
    frame().await;
}

async fn fall_off_roof(stage: &Shared) {
    stage.get().time_rate = 0.01;
    stage.pose("fallFast");
    stage.act(Action::Gravity(true));
    stage.act(Action::SetSpeed(vec2(300.0, -200.0)));
    stage.tween(1.5, |stage, progress| {
        // He may be gone by the end of it.
        if let Some(boss) = &mut stage.get().boss {
            boss.rotation = sine_in_out(progress) * -100.0_f32.to_radians();
        }
    });
    let mut speed = point(-100.0, -250.0);
    let mut time = 0.0;
    while time < 2.0 {
        let delta = stage.delta();
        speed.x = approach(speed.x, 0.0, delta * 400.0);
        speed.y += delta * 800.0;
        stage.boss(|boss| {
            boss.position = shifted(boss.position, speed.x * delta, speed.y * delta);
        });
        {
            let stage = &mut *stage.get();
            stage.night = approach(stage.night, 0.0, DELTA);
            stage.time_rate = approach(stage.time_rate, 1.0, DELTA * 0.6);
        }
        frame().await;
        time += stage.delta();
    }
    stage.act(shake((0.0, -1.0), 0.5));
    stage.wait(1.0).await;
}

/// Oshiro is himself again, and goes home. So does the player.
async fn part_ways(stage: &Shared) {
    let landing = stage.get().landing;
    stage.act(Action::PlacePlayer((stage.body().x as i32, landing)));
    stage.pose("tired");
    let left = {
        let stage = &mut *stage.get();
        stage.boss = None;
        let left = stage.bounds.x as f32;
        let mut oshiro = Oshiro::new(point(left + 110.0, landing as f32), 1.0);
        oshiro.animation.play(&OSHIRO_FALL);
        oshiro.expressive = false;
        oshiro.shy = false;
        oshiro.glow = Some(Glow {
            above: 8.0,
            fades: (16.0, 32.0),
        });
        stage.oshiro = Some(oshiro);
        left
    };
    let view = shifted(stage.get().camera_target(), 0.0, 40.0);
    nested(stage.camera_to(view, 1.0, cube_out)).await;
    stage.wait(1.5).await;
    stage.act(Action::PlayMusic(Some("event:/music/lvl3/intro")));
    stage.wait(3.0).await;
    let at = stage.oshiro(|oshiro| {
        oshiro.animation.play(&OSHIRO_RECOVER);
        oshiro.position
    });
    stage.sound("event:/char/oshiro/chat_get_up", at);
    let feet = at.y + 4.0;
    while stage.oshiro_at().y != feet {
        let step = 6.0 * stage.delta();
        stage.oshiro(|oshiro| oshiro.position.y = approach(oshiro.position.y, feet, step));
        frame().await;
    }
    stage.wait(0.6).await;
    nested(stage.say(Line::Ending, &[Cue::OshiroTurns])).await;
    stage.pan_by(-80.0, 3.0);
    stage.wait(0.5).await;
    stage.oshiro(|oshiro| oshiro.scale.x = -1.0);
    stage.wait(0.2).await;
    stage.sound("event:/char/oshiro/move_08_roof07_exit", stage.oshiro_at());
    let mut turn = 0.0_f32;
    while stage.oshiro_at().x > left - 16.0 {
        {
            let stage = &mut *stage.get();
            turn += stage.delta * 2.0;
            let oshiro = stage.oshiro.as_mut().expect("he walks");
            oshiro.position.x -= 40.0 * stage.delta;
            oshiro.bob = turn.sin() * 2.0;
            let Point { x, y } = oshiro.position;
            let box_ = pixels(x - 4.0, y - 8.0, 8.0, 8.0);
            let doors = &mut stage.doors;
            if let Some(door) = doors.iter_mut().find(|door| door.area().overlaps(box_)) {
                stage.actions.extend(door.open(x));
            }
        }
        frame().await;
    }
    stage.pan_by(80.0, 2.0);
    stage.wait(1.2).await;
    stage.act(Action::PlayerAnimation(None));
    let x = stage.body().x - 16.0;
    nested(stage.walk_to(x)).await;
    stage.wait(2.0).await;
    stage.face(Facing::Right);
    stage.wait(1.0).await;
}

impl Shared {
    /// Moves the view sideways beside this script.
    fn pan_by(&self, x: f32, seconds: f32) {
        let to = shifted(self.get().camera, x, 0.0);
        let stage = self.clone();
        self.spawn(async move { stage.camera_to(to, seconds, cube_in_out).await });
    }
}

// ---------------------------------------------------------------------------
// Skipping, and the textbox
// ---------------------------------------------------------------------------

/// Runs alone: nothing else moves until it ends.
async fn skip(stage: Shared, scene: Cutscene) {
    // The black first closes in on the next tick.
    frame().await;
    stage.start_fade(0.25, true);
    stage.wipe_done().await;
    frame().await;
    match scene {
        Cutscene::Lobby => end_lobby(&stage, true),
        Cutscene::Guestbook | Cutscene::Diary => stage.end(),
        Cutscene::Hallway | Cutscene::Hallway2 => end_hallway(&stage, scene, true),
        Cutscene::Memo => end_memo(&stage),
        Cutscene::Clutter => end_clutter(&stage, true),
        Cutscene::ClutterTalk => end_clutter_talk(&stage),
        Cutscene::TheoEscape => end_theo_escape(&stage, true),
        Cutscene::TheoVents => end_vent_talk(&stage),
        Cutscene::Breakdown => end_breakdown(&stage, true),
        Cutscene::Suite => end_suite(&stage, true),
        Cutscene::SuiteTalk => end_suite_talk(&stage),
        Cutscene::Rooftop => end_rooftop(&stage, true),
        Cutscene::Ending => {
            stage.act(Action::PlayMusic(Some("event:/music/lvl3/intro")));
            stage.act(Action::StopSound(Voice::Slam));
            stage.act(Action::StopGameplaySounds);
            stage.get().leaving = true;
            return stage.act(Action::LeaveChapter);
        }
    }
    stage.get().zoom = Zoom::default();
    stage.start_fade(0.25, false);
    // The pause menu still offers no retry until the room shows again.
    stage.get().cutscene = Some(scene);
    nested(stage.wipe_done()).await;
    let mut stage = stage.get();
    stage.wipe = None;
    stage.cutscene = None;
}

async fn run_cue(stage: Shared, cue: Cue) {
    let stage = &stage;
    match cue {
        Cue::ZoomOut => {
            stage.wait(0.2).await;
            nested(stage.zoom_back()).await;
            stage.wait(0.2).await;
        }
        Cue::Collapse => {
            collapse(stage);
            stage.wait(0.5).await;
        }
        Cue::PaceLeft => stage.pace(true).await,
        Cue::PaceRight => stage.pace(false).await,
        Cue::StandUp => {
            let at = stage.oshiro(|oshiro| {
                oshiro.pop(&OSHIRO_IDLE, false);
                oshiro.position
            });
            stage.sound("event:/char/oshiro/chat_get_up", at);
            stage.wait(0.25).await;
        }
        Cue::WalkLeft | Cue::WalkRight => {
            let aside = if matches!(cue, Cue::WalkLeft) {
                -24.0
            } else {
                0.0
            };
            let target = shifted(stage.get().home, aside, 0.0);
            stage.oshiro(|oshiro| oshiro.expressive = false);
            nested(stage.move_oshiro(target)).await;
            stage.oshiro(|oshiro| oshiro.expressive = true);
        }
        Cue::FirstDust => {
            burst_into_dust(stage, true).await;
            stage.wait(0.5).await;
        }
        Cue::MoreDust => {
            burst_into_dust(stage, false).await;
            recover(stage).await;
        }
        Cue::ShadowAppears => appear_in_mirror(stage).await,
        Cue::ShadowBreaksOut => break_out_of_mirror(stage).await,
        Cue::ShadowLeaves => break_ceiling(stage).await,
        Cue::Wander => wander(stage).await,
        Cue::Console => {
            let x = stage.oshiro_at().x as i32 - 16;
            nested(stage.walk_to_exactly(x, false)).await;
        }
        Cue::JumpBack => {
            let x = stage.oshiro_at().x as i32 - 24;
            nested(stage.walk_to_exactly(x, true)).await;
            stage.wait(0.8).await;
        }
        Cue::CollapseInSuite => {
            collapse(stage);
            frame().await;
        }
        Cue::Pause => stage.wait(2.0).await,
        Cue::WalkAway => walk_away(stage).await,
        Cue::TurnAround => {
            stage.wait(0.25).await;
            stage.face(Facing::Left);
            stage.wait(0.1).await;
            let y = {
                let stage = stage.get();
                stage.boss_spawn().y - stage.bounds.y as f32 - 8.0
            };
            nested(stage.zoom_to(150.0, y)).await;
        }
        Cue::OshiroEnters => enter_oshiro(stage).await,
        Cue::OshiroAngers => anger_oshiro(stage).await,
        Cue::Smash => nested(smash_roof(stage, 0.0, false)).await,
        Cue::OshiroTurns => {
            stage.wait(1.0).await;
            stage.oshiro(|oshiro| oshiro.scale.x = -1.0);
            stage.wait(0.2).await;
        }
        Cue::LeaveVent => {
            stage.theo(|theo| theo.animation.play(&THEO_IDLE));
            stage.wait(0.1).await;
            stage.theo(|theo| theo.scale.x = -1.0);
        }
        Cue::GoToVent => {
            stage.theo(|theo| theo.scale.x = 1.0);
            stage.wait(0.1).await;
            let at = stage.theo(|theo| {
                theo.animation.play(&THEO_GO_TO_VENT);
                theo.position
            });
            stage.sound("event:/char/theo/resort_vent_grab", at);
            stage.wait(0.25).await;
        }
        Cue::RemoveVent => {
            stage.wait(0.8).await;
            let at = stage.theo(|theo| {
                theo.animation.play(&THEO_FALL_VENT);
                theo.position
            });
            stage.sound("event:/char/theo/resort_vent_rip", at);
            stage.wait(0.8).await;
            let falls = stage.get().grate.as_mut().map(Grate::fall);
            falls.into_iter().for_each(|action| stage.act(action));
            stage.wait(0.8).await;
            stage.theo(|theo| theo.scale.x = -1.0);
            stage.wait(0.25).await;
        }
        Cue::GivePhone => {
            stage.theo(|theo| {
                theo.animation.play(&THEO_WALK);
                theo.scale.x = -1.0;
            });
            while stage.theo(|theo| theo.position.x) > stage.body().x + 24.0 {
                let step = Theo::SPEED * stage.delta();
                stage.theo(|theo| theo.position.x -= step);
                frame().await;
            }
            stage.theo(|theo| theo.animation.play(&THEO_IDLE));
            stage.wait(1.0).await;
        }
    }
}

fn collapse(stage: &Shared) {
    let at = stage.oshiro(|oshiro| {
        oshiro.animation.play(&OSHIRO_FALL);
        oshiro.position
    });
    stage.sound("event:/char/oshiro/chat_collapse", at);
}

/// Oshiro gets up after his breakdown.
async fn recover(stage: &Shared) {
    stage.wait(1.0).await;
    while stage.get().anxiety > 0.0 {
        {
            let stage = &mut *stage.get();
            stage.anxiety -= stage.delta;
        }
        frame().await;
    }
    nested(stage.zoom_back()).await;
    let x = stage.get().bounds.x + 200;
    nested(stage.walk_to_exactly(x, false)).await;
    stage.wait(1.0).await;
    let at = stage.oshiro(|oshiro| {
        oshiro.animation.play(&OSHIRO_RECOVER);
        oshiro.position
    });
    stage.sound("event:/char/oshiro/chat_get_up", at);
    stage.wait(0.7).await;
    stage.oshiro(|oshiro| oshiro.scale.x = 1.0);
    stage.wait(0.5).await;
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
        let input = self.stage.get().input;
        input.confirm || input.cancel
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
// Each tick
// ---------------------------------------------------------------------------

impl Stage {
    /// Angry Oshiro keeps to the view's left edge, on whole pixels.
    fn view_left(&self) -> f32 {
        self.camera.x.floor()
    }

    fn take_input(&mut self, input: Input) {
        self.input = input;
        self.camera = input.camera;
        self.clock = input.clock;
        self.lighting = input.lighting;
        self.delta = DELTA * self.time_rate;
    }

    fn look(&mut self, player: &Player, world: &World) {
        let (x, y) = player.position();
        let rect = |it: crate::player::Rect| Rect::new(it.x, it.y, it.width, it.height);
        let hitbox = rect(player.hitbox());
        let body = Body {
            x: x as f32,
            y: y as f32,
            hitbox,
            hurtbox: rect(player.hurtbox()),
            facing: player.facing,
            speed: player.speed,
            on_ground: world.ground_below(hitbox, 1, true).is_some(),
            stood: player.on_ground(),
            wall_left: world.solid_at(hitbox.offset(-1, 0)).is_some(),
            wall_right: world.solid_at(hitbox.offset(1, 0)).is_some(),
            in_control: player.state() == State::Normal,
            climbing: player.state() == State::Climb,
            dead: player.state() == State::Dead,
        };
        if self.roof.is_some() {
            let mut fallen = body.hitbox;
            world.slide(&mut fallen, Axis::Y, self.bounds.height, true);
            self.landing = fallen.bottom();
        }
        self.body = Some(body);
    }

    /// The player, unless dead.
    fn living(&self) -> Option<Body> {
        self.body.filter(|body| !body.dead)
    }

    fn light(&mut self, opacity: f32) {
        self.lighting = opacity;
        self.actions.push(Action::SetLighting(opacity));
    }

    fn move_camera(&mut self, to: Point) {
        self.camera = to;
        self.actions.push(Action::MoveCamera(to));
    }

    fn set_music_layer(&mut self, layer: i32, value: f32) {
        let last = &mut self.layers[layer as usize - 1];
        if last.replace(value) != Some(value) {
            self.actions.push(Action::SetMusicLayer { layer, value });
        }
    }

    /// The view with `at` in its middle, as far as the room goes.
    fn view_from(&self, at: Point) -> Point {
        let clamp = |middle: f32, view: f32, start: i32, size: i32| {
            let start = start as f32;
            (middle - view / 2.0).clamp(start, start + size as f32 - view)
        };
        let maps::Rect {
            x,
            y,
            width,
            height,
        } = self.bounds;
        point(
            clamp(at.x, VIEW.0, x, width),
            clamp(at.y, VIEW.1, y, height),
        )
    }

    /// Where the view belongs for the player as the scripts leave them.
    fn camera_target(&self) -> Point {
        let body = self.body.expect("the scene has a player");
        let (x, y) = (body.x, body.y);
        let offset = self.input.camera_offset;
        self.view_from(point(x + offset.x, y + offset.y))
    }

    /// Oshiro holds these doors shut until he has asked for a clean-up, and
    /// again once their clutter is gone.
    fn is_locked(&self, color: Clutter) -> bool {
        !self.doors_open || self.cleared[color as usize]
    }

    /// The clutter doors that the player may go through, from top to bottom.
    fn unlocked_doors(&self) -> Vec<usize> {
        let doors = &self.ghost_doors;
        let is_open = |door: &usize| doors[*door].color.is_some_and(|it| !self.is_locked(it));
        let mut open: Vec<usize> = (0..doors.len()).filter(is_open).collect();
        open.sort_by_key(|door| doors[*door].area.y);
        open
    }

    fn crawl_out(&mut self) {
        let room = self.bounds;
        if let Some(theo) = &mut self.theo {
            theo.crawl_out(room);
        }
    }

    fn show_theo_in_vent(&mut self) {
        self.vent_dust = None;
        if let Some(theo) = &mut self.theo {
            theo.visible = true;
            theo.offset.y = Theo::OUT_OF_VENT;
            self.talker = Some(Talker::new(Listener::Vents, theo.position));
        }
    }

    // Before the player moves. All of this sees them as the last tick did.

    fn update_doors(&mut self, world: &World) {
        let delta = self.delta;
        for door in &mut self.doors {
            self.actions.extend(door.update(world, delta));
        }
        for trapdoor in &mut self.trapdoors {
            trapdoor.animation.update(delta);
        }
    }

    /// The original moves these with its solids, after the scripts.
    fn update_ghost_doors(&mut self) {
        let delta = self.delta;
        let hitbox = self.living().map(|body| body.hitbox);
        for index in 0..self.ghost_doors.len() {
            let locked = self.ghost_doors[index]
                .color
                .is_some_and(|color| self.is_locked(color));
            let door = &mut self.ghost_doors[index];
            if !door.block.solid && locked && !hitbox.is_some_and(|it| it.overlaps(door.area)) {
                door.set_shut(true);
                self.actions.push(door.bump());
            }
            door.wiggle.update(delta);
            door.animation.update(delta);
        }
    }

    fn update_people(&mut self) {
        let delta = self.delta;
        let speaker = self.textbox.as_ref().and_then(Textbox::portrait);
        if let Some(oshiro) = &mut self.oshiro {
            oshiro.moves_last = oshiro.changed;
            if !oshiro.moves_last {
                self.actions
                    .extend(oshiro.update(speaker, self.bounds, delta));
            }
        } else if let Some(bell) = self.bell.take() {
            self.limelight = None;
            self.talker = Some(Talker::new(Listener::Bell, bell));
        }
        if let Some(theo) = &mut self.theo {
            if !theo.update(delta, &mut self.actions) {
                self.theo = None;
            } else if let Some(grate) = self.grate.as_mut().filter(|it| !it.overhead) {
                let tugs = theo.animation.plays(&THEO_PULL_VENT) && theo.animation.frame > 0;
                grate.offset = if tugs { 0.0 } else { 1.0 };
            }
        }
    }

    fn console_position(&self) -> Option<Point> {
        self.talker
            .as_ref()
            .filter(|t| t.listener == Listener::Pico8)
            .map(|t| t.at)
    }

    /// Returns whom the player starts to talk to.
    fn update_talker(&mut self) -> Option<Listener> {
        // The prompt keeps its look while a scene hides it.
        let shows = self.shows_prompt();
        let (talker, body) = (self.talker.as_mut()?, self.body?);
        let talks = talker.update(body, self.input.talk, shows, self.delta);
        let lit = talker.hovered && talker.hover_time > 0.1;
        if shows && lit != std::mem::replace(&mut talker.lit, lit) {
            let event = match (talker.listener, lit) {
                (Listener::Lobby, true) => "event:/ui/game/hotspot_note_in",
                (Listener::Lobby, false) => "event:/ui/game/hotspot_note_out",
                (_, true) => "event:/ui/game/hotspot_main_in",
                (_, false) => "event:/ui/game/hotspot_main_out",
            };
            self.actions.push(sound(event, Point::default()));
        }
        talks.then_some(talker.listener)
    }

    fn shows_prompt(&self) -> bool {
        self.textbox.is_none() && self.living().is_some_and(|body| body.in_control)
    }

    /// Returns the scene that the player has come close enough to start.
    fn approached(&mut self) -> Option<Cutscene> {
        let (scene, body) = (self.awaits?, self.living()?);
        let left = self.bounds.x as f32;
        let oshiro = self
            .oshiro
            .as_ref()
            .map_or(point(0.0, 0.0), |it| it.position);
        let comes = match scene {
            Cutscene::Hallway | Cutscene::Hallway2 => body.x > oshiro.x - 60.0,
            Cutscene::Clutter => body.x < oshiro.x + 32.0 && body.y <= oshiro.y,
            Cutscene::Breakdown => {
                let middle = self.bounds.y + self.bounds.height / 2;
                (body.x <= left + 370.0 && body.stood && body.y < middle as f32)
                    || body.x <= left + 320.0
            }
            Cutscene::TheoEscape => body.x > self.vent_x - 100.0,
            _ => false,
        };
        comes.then(|| self.awaits.take()).flatten()
    }

    /// The music thins out near Oshiro, until the player talks to him.
    fn mix_by_distance(&mut self) {
        let Some(oshiro) = self.oshiro.as_ref().filter(|_| self.expects_talk) else {
            return;
        };
        let from = shifted(oshiro.position, 0.0, -4.0);
        let volume = self.living().map_or(1.0, |body| {
            part(distance(from, center(body.hitbox)), 40.0, 128.0)
        });
        self.set_music_layer(1, volume);
        self.set_music_layer(2, 1.0 - volume);
    }

    fn rattle_vent(&mut self) {
        let (Some(delay), Some(theo)) = (&mut self.vent_dust, &self.theo) else {
            return;
        };
        *delay -= self.delta;
        if *delay > 0.0 {
            return;
        }
        *delay = 1.0 + self.random.below(3) as f32;
        self.actions.push(Action::Particles {
            kind: Particle::VentDust,
            count: 8,
            at: theo.position,
            spread: point(6.0, 0.0),
            angle: None,
        });
        if let Some(grate) = self.grate.as_mut().filter(|it| it.falling.is_none()) {
            grate.rattle = 0.5;
            let event = "event:/char/theo/resort_ceilingvent_shake";
            self.actions.push(sound(event, grate.position));
        }
    }

    // The player, and what they touch

    /// Returns the trapdoor that the player pushes up from below.
    fn touch_doors(&mut self) -> Option<usize> {
        let body = self.living()?;
        touch_doors(
            &mut self.doors,
            &mut self.trapdoors,
            body.hurtbox,
            body.x,
            body.speed.y,
            &mut self.actions,
        )
    }

    /// The switch sinks under the player and rises again.
    fn update_switch(&mut self, world: &mut World) {
        let player = self.living();
        let delta = self.delta;
        let Some(switch) = &mut self.switch else {
            return;
        };
        switch.animation.update(delta);
        let platform = world.platform(switch.platform).expect("it stays");
        let from = platform.rect;
        let exact = from.y as f32 + platform.remainder[1];
        let stands = player.is_some_and(|body| body.hitbox.overlaps(from.offset(0, -1)));
        let (rest, width) = if stands {
            switch.speed = approach(switch.speed.max(0.0), 70.0, 200.0 * delta);
            let sinks = if switch.is_pressed { 2.0 } else { 4.0 };
            (switch.rest_y + sinks, 1.2)
        } else {
            switch.speed = approach(switch.speed.min(0.0), -150.0, 200.0 * delta);
            (switch.rest_y, 1.0)
        };
        let moved = approach(exact, rest, switch.speed.abs() * delta) - exact;
        let lift = moved / delta;
        if moved != 0.0 {
            // The level carries the same player in and out of scenes.
            let _ = world.move_platform(switch.platform, Axis::Y, moved, lift, &mut []);
            let to = world.platform(switch.platform).expect("it stays").rect;
            switch.position.y = to.y as f32;
            if to != from {
                self.actions.push(Action::Effect(Effect::BlockMoved {
                    id: switch.platform,
                    from,
                    to,
                    lift_speed: (0.0, lift),
                }));
            }
        }
        if stands != std::mem::replace(&mut switch.stood_on, stands) {
            let event = if stands {
                "event:/game/03_resort/clutterswitch_squish"
            } else {
                "event:/game/03_resort/clutterswitch_return"
            };
            self.actions.push(sound(event, switch.position));
        }
        switch.scale_x = approach(switch.scale_x, width, 0.8 * delta);
    }

    /// The screen warps as Oshiro transforms.
    fn update_dread(&mut self) {
        if self.cutscene != Some(Cutscene::Rooftop) {
            return;
        }
        self.anxiety = self.unease * (1.0 + self.flicker);
        if calc::scene_interval(self.clock, self.delta, 0.05) {
            self.flicker = self.random.next() * 0.4 - 0.2;
        }
    }

    // After the scripts

    fn emit_sparks(&mut self) {
        let Some(oshiro) = self.oshiro.as_ref().filter(|_| self.sparks) else {
            return;
        };
        if !calc::scene_interval(self.clock, self.delta, 0.025) {
            return;
        }
        let random = &mut self.random;
        let mut reach = || (4 + random.below(8)) as f32 * random.side();
        let (x, y) = (reach(), reach() - 12.0);
        self.actions.push(Action::Particles {
            kind: Particle::Spark,
            count: 1,
            at: shifted(oshiro.position, x, y),
            spread: Point::default(),
            angle: Some(y.atan2(x)),
        });
    }

    /// Call it on both sides of the textbox's update: she has her turn on one.
    fn update_badeline(&mut self, before_textbox: bool) {
        let speaker = self.textbox.as_ref().and_then(Textbox::portrait);
        let her = self.badeline.as_mut();
        if let Some(her) = her.filter(|her| her.before_textbox == before_textbox)
            && !std::mem::take(&mut her.fresh)
            && her.update(speaker, self.delta)
        {
            let step = sound("event:/char/badeline/footstep", her.position);
            self.actions.push(step);
        }
    }

    fn update_figures(&mut self) {
        let (clock, delta) = (self.clock, self.delta);
        if let Some(oshiro) = self.oshiro.as_mut().filter(|oshiro| oshiro.moves_last) {
            self.actions.extend(oshiro.update(None, self.bounds, delta));
        }
        if let Some(mirror) = &mut self.mirror {
            // The original places her steps far off, at the mirror's own
            // coordinates, so nobody hears them. Nor does she hear the talk.
            if let Some(her) = &mut mirror.badeline {
                her.update(None, delta);
            }
            if let Some(glass) = &mut mirror.glass {
                glass.update(delta);
            }
        }
        for cabinet in &mut self.cabinets {
            cabinet.animation.update(delta);
        }
        if let Some(bolt) = &mut self.bolt {
            bolt.animation.update(delta);
        }
        self.bolt = self.bolt.take().filter(|bolt| !bolt.animation.done);
        if let Some(memo) = &mut self.memo {
            memo.timer += delta;
        }
        if let Some(roof) = self.roof.as_mut().filter(|roof| roof.shaking > 0.0) {
            if calc::scene_interval(clock, delta, 0.04) {
                roof.shake = self.random.shake();
            }
            roof.shaking -= delta;
            if roof.shaking <= 0.0 {
                roof.shake = Point::default();
            }
        }
        self.float_clutter();
    }

    fn float_clutter(&mut self) {
        let player = self.living();
        for index in 0..self.pieces.len() {
            let piece = &self.pieces[index];
            if piece.grounded || !piece.visible {
                continue;
            }
            if piece.delay <= 0.0 && player.is_some_and(|body| piece.carries(body)) {
                self.weigh_down(index);
            }
            self.pieces[index].update(self.delta);
        }
    }

    /// Presses a piece down, with all that it rests on.
    fn weigh_down(&mut self, index: usize) {
        let mut seen = vec![false; self.pieces.len()];
        let mut pressed = vec![index];
        while let Some(index) = pressed.pop() {
            if !std::mem::replace(&mut seen[index], true) {
                let piece = &mut self.pieces[index];
                piece.float = 0.0;
                piece.delay = 0.1;
                pressed.extend(&piece.below);
            }
        }
    }

    /// Makes the world's solids what the scripts made of them.
    fn sync_solids(&self, world: &mut World) {
        let bases = self.bases.iter().map(|base| base.block);
        let doors = self.ghost_doors.iter().map(|door| door.block);
        let roof = self.roof.iter().map(|roof| roof.block);
        for block in bases.chain(doors).chain(roof) {
            let platform = world.platform_mut(block.platform);
            platform.expect("the story's solids stay").collidable = block.solid;
        }
    }
}

// ---------------------------------------------------------------------------
// The story of a room
// ---------------------------------------------------------------------------

pub struct Resort {
    stage: Shared,
    /// People come before the player in each tick, scenes after.
    early: Vec<Script>,
    late: Vec<Script>,
    /// Whether the late scripts are run before the player moves after all. See
    /// [`Resort::update`].
    leads: bool,
    /// The swaying tiles of the last roof.
    sways: Vec<Script>,
    /// Oshiro's pacing, which a talk cuts short.
    pacing: Option<Script>,
    /// The `{trigger}` that the textbox waits for.
    cue: Option<Script>,
    skip: Option<Script>,
}

impl Resort {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        let stage = &mut *self.stage.get();
        tour.all("oshiro", stage.oshiro.iter_mut().map(|it| &mut it.position));
        tour.all("angry oshiro", stage.boss.iter_mut().map(|it| &mut it.position));
        tour.all("resort badeline", stage.badeline.iter_mut().map(|it| &mut it.position));
        tour.all("resort theo", stage.theo.iter_mut().map(|it| &mut it.position));
        tour.all("creature", stage.creatures.iter_mut().map(|it| &mut it.position));
        tour.all("clutter", stage.flyers.iter_mut().flatten().map(|it| &mut it.position));
    }

    /// A copy with a stage of its own. Scripts do not come along: see
    /// [`crate::runtime::copy_whole`].
    pub(crate) fn copy(&self) -> Resort {
        Resort {
            stage: self.stage.copy(),
            early: self.early.clone(),
            late: self.late.clone(),
            leads: self.leads.clone(),
            sways: self.sways.clone(),
            pacing: self.pacing.clone(),
            cue: self.cue.clone(),
            skip: self.skip.clone(),
        }
    }

    /// Sets up a room. `player` is the hitbox of a player who walks in from
    /// another room, and none when the level loads or they respawn.
    pub fn load(
        room: &Room,
        save: &SaveData,
        world: &mut World,
        texts: Rc<Texts>,
        art: &ClutterArt,
        player: Option<Rect>,
    ) -> Resort {
        let session = save.session();
        let mut stage = Stage {
            texts,
            room: room.name.clone(),
            bounds: room.bounds,
            a_side: session.area.mode == AreaMode::Normal,
            input: Input {
                confirm: false,
                cancel: false,
                up: false,
                down: false,
                talk: false,
                pico8_unlocked: false,
                camera: Point::default(),
                camera_offset: Point::default(),
                clock: 0.0,
                lighting: BASE_LIGHTING,
            },
            camera: Point::default(),
            clock: 0.0,
            delta: DELTA,
            time_rate: 1.0,
            lighting: BASE_LIGHTING,
            lighting_add: session.lighting_alpha_add,
            // What the lobby goes back to if its scene is skipped before it starts.
            usual_lighting: 0.0,
            layers: [None; 2],
            body: None,
            backwards: false,
            settles: None,
            landing: 0,
            snaps_camera: false,
            player_bob: 0.0,
            oshiro: None,
            home: Point::default(),
            tidied: 0,
            pace_timer: 0.0,
            expects_talk: false,
            limelight: None,
            sparks: false,
            machine_playing: false,
            at_console: false,
            launch_pico8: false,
            bell: None,
            awaits: None,
            asked: CLUTTER_FLAGS.map(|flag| session.flag(flag)),
            boss: None,
            boss_to_come: None,
            badeline: None,
            theo: None,
            vent_x: 0.0,
            grate: None,
            vent_dust: None,
            talker: None,
            met_theo: save.flags.contains(MET_THEO),
            theo_knows_name: save.flags.contains(THEO_KNOWS_NAME),
            memo_read: session.flag(MEMO_FLAG),
            sad_talks: session.counter(SAD_COUNTER).clamp(0, 6) as usize,
            bases: Vec::new(),
            pieces: Vec::new(),
            frames: [0, 1, 2].map(|color| art.sizes[color].len()),
            flyers: Vec::new(),
            cabinets: Vec::new(),
            switch: None,
            ghost_doors: Vec::new(),
            doors: Vec::new(),
            trapdoors: Vec::new(),
            mirror: None,
            roof: None,
            creatures: Vec::new(),
            memo: None,
            bolt: None,
            night: 0.0,
            cleared: CLEARED_FLAGS.map(|flag| session.flag(flag)),
            doors_open: session.flag(DOOR_OPEN_FLAG),
            opening: None,
            cutscene: None,
            coming: None,
            textbox: None,
            cues: &[],
            fresh_textbox: false,
            zoom: Zoom::default(),
            wipe: None,
            leaving: false,
            anxiety: 0.0,
            anxiety_origin: point(0.5, 0.5),
            unease: 0.0,
            flicker: 0.0,
            pace: 1.0,
            random: Random(0x9E37_79B9),
            actions: Vec::new(),
            early: Vec::new(),
            sways: Vec::new(),
            late: Vec::new(),
            scene_is_over: false,
        };
        let flag = |name: &str| session.flag(name);
        for entity in &room.entities {
            stage.place(entity, &flag, world, player);
        }
        for decal in room.foreground_decals.iter().chain(&room.background_decals) {
            place_solid_decal(decal, room.bounds, world);
        }
        stage.pieces = lay_clutter(&stage.bases, room.bounds, world, art, &mut stage.random);
        stage.sync_solids(world);

        let shared = Shared(Rc::new(RefCell::new(stage)));
        let first = shared.clone();
        let (scene, paces, vent) = {
            let stage = shared.get();
            let paces = stage.expects_talk && !stage.asked[0];
            (stage.cutscene, paces, stage.vent_dust.is_some())
        };
        let scene: Option<Script> = match scene {
            Some(Cutscene::Suite) => Some(Box::pin(visit_suite(first))),
            Some(Cutscene::Rooftop) => Some(Box::pin(start_chase(first))),
            Some(Cutscene::Ending) => Some(Box::pin(end_chapter(first))),
            _ => None,
        };
        shared.get().late.extend(scene);
        if vent {
            let appears = Box::pin(appear_in_vent(shared.clone()));
            shared.get().early.push(appears);
        }
        Resort {
            pacing: paces.then(|| -> Script { Box::pin(keep_pacing(shared.clone())) }),
            stage: shared,
            early: Vec::new(),
            sways: Vec::new(),
            late: Vec::new(),
            leads: false,
            cue: None,
            skip: None,
        }
    }

    /// What to do before the room shows. [`Resort::update`] returns it
    /// otherwise.
    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.stage.get().actions)
    }

    /// Starts the scene that a trigger of the map asks for, on the next tick.
    /// Returns false for events that are not this chapter's.
    pub fn begin(&mut self, event: Event) -> bool {
        let stage = self.stage.clone();
        let (scene, script): (Cutscene, Script) = match event {
            Event::Guestbook => {
                let scene = Cutscene::Guestbook;
                (scene, Box::pin(read(stage, scene, Line::Guestbook)))
            }
            Event::Diary => {
                let scene = Cutscene::Diary;
                (scene, Box::pin(read(stage, scene, Line::Diary)))
            }
            Event::Memo => (Cutscene::Memo, Box::pin(read_memo(stage))),
            _ => return false,
        };
        self.stage.get().queue_scene(scene, script);
        true
    }

    /// Angry Oshiro comes, from here: the map's `oshiroTrigger`.
    pub fn start_oshiro(&mut self, at: Point) {
        let stage = &mut *self.stage.get();
        let mut boss = Boss::new(at, false);
        if let Some(player) = stage.living() {
            boss.position.y = Boss::height(player.hitbox, stage.bounds);
        }
        stage.add_boss(boss);
    }

    /// Angry Oshiro leaves after his next charge.
    pub fn stop_oshiro(&mut self) {
        if let Some(boss) = &mut self.stage.get().boss {
            boss.leaves = true;
        }
    }

    /// For `player::World::dashed_into`. `None` if the solid is not one of
    /// these. `direction` is the player's, so `(0, 1)` is down.
    pub fn dashed_into(
        &mut self,
        world: &mut World,
        id: PlatformId,
        direction: (i32, i32),
    ) -> Option<DashCollision> {
        let stage = &mut *self.stage.get();
        let mut doors = stage.ghost_doors.iter_mut();
        if let Some(door) = doors.find(|door| door.block.platform == id) {
            stage.actions.push(door.bump());
            return Some(DashCollision::Bounce);
        }
        let switch = stage.switch.as_mut().filter(|it| it.platform == id)?;
        if !switch.is_pressed && direction == (0, 1) {
            let middle = shifted(switch.position, 16.0, -10.0);
            switch.press(world);
            switch.light = (64.0, 128.0);
            switch.scale_x = 1.5;
            let color = switch.color;
            stage.cleared[color as usize] = true;
            stage.doors_open = false;
            stage.actions.extend([
                Action::Effect(Effect::Freeze(0.2)),
                Action::SetFlag(CLEARED_FLAGS[color as usize], true),
                Action::SetFlag(DOOR_OPEN_FLAG, false),
                shake((0.0, 1.0), 0.6),
                Action::Particles {
                    kind: Particle::SwitchPressed,
                    count: 20,
                    at: middle,
                    spread: point(16.0, 8.0),
                    angle: None,
                },
            ]);
            // The switch has its turn after the player, still in this tick.
            self.late.push(Box::pin(tidy_up(self.stage.clone(), color)));
        }
        Some(DashCollision::Normal)
    }

    /// NPCs and any scene ahead of the player in depth order.
    pub fn before_player(&mut self, input: Input, player: &Player, world: &World) -> Vec<Action> {
        {
            let stage = &mut *self.stage.get();
            stage.take_input(input);
            if let Some(mut boss) = stage.boss_to_come.take() {
                boss.offset = boss.position.x - stage.view_left();
                stage.add_boss(boss);
            }
        }
        if self.skip.is_some() {
            return Vec::new();
        }
        if player.state() == State::Dead {
            self.abandon();
        }
        {
            let stage = &mut *self.stage.get();
            self.early.append(&mut stage.early);
            self.late.append(&mut stage.late);
            stage.coming = None;
            stage.look(player, world);
            stage.update_doors(world);
            stage.update_people();
        }
        if let Some(pacing) = &mut self.pacing {
            resume(pacing);
        }
        self.early.retain_mut(|script| !resume(script));
        {
            let stage = &mut *self.stage.get();
            stage.pace_timer += stage.delta;
            if let Some(oshiro) = &mut stage.oshiro {
                oshiro.shine(stage.bounds, stage.delta);
            }
        }
        self.meet_people();
        let ends = self.stage.get().roof.is_some();
        // What shares a depth is updated in the order in which it was given that depth. A
        // scene is newer than the player and so comes after, unless it began while the
        // player came back: the end of a respawn sets the player's depth anew, and puts
        // the player behind the scene until the scene is over.
        if self.late.is_empty() {
            self.leads = false;
        } else if player.state() == State::Respawn {
            self.leads = true;
        }
        if self.leads && !ends {
            self.run_late();
        }
        Self::player_actions(&mut self.stage.get(), world)
    }

    /// The player has moved. Contacts use their current colliders, and
    /// commands issued here only affect movement on the following turn.
    pub fn update(
        &mut self,
        camera: Point,
        player: &Player,
        world: &mut World,
        traversal: &mut Traversal,
        portraits: &mut dyn Portraits,
    ) -> Vec<Action> {
        self.stage.get().camera = camera;
        if let Some(skip) = &mut self.skip {
            if resume(skip) {
                self.skip = None;
            }
            return self.finish(world, traversal);
        }
        if player.state() == State::Dead {
            self.abandon();
        }
        let ends = self.stage.get().roof.is_some();
        {
            let stage = &mut *self.stage.get();
            stage.look(player, world);
            stage.touch_boss();
            if let Some(trapdoor) = stage.touch_doors() {
                let lifts = lift_trapdoor(self.stage.clone(), trapdoor);
                stage.early.push(Box::pin(lifts));
            }
            stage.update_switch(world);
            stage.update_dread();
            let (clock, delta) = (stage.clock, stage.delta);
            stage
                .grate
                .take_if(|grate| !grate.update(world, clock, delta));
        }
        // The chapter's last scene runs after everyone else, all others before.
        if !self.leads && !ends {
            self.run_late();
        }
        {
            let stage = &mut *self.stage.get();
            stage.update_ghost_doors();
            stage.emit_sparks();
            stage.update_badeline(true);
        }
        self.update_textbox(portraits);
        // Between the talk and the scene: the tiles start to sway on the tick
        // of a blow in the talk, and stop on the tick after a blow in the scene.
        self.sways.append(&mut self.stage.get().sways);
        self.sways.retain_mut(|script| !resume(script));
        {
            let stage = &mut *self.stage.get();
            stage.update_badeline(false);
            stage.update_figures();
            stage.update_boss();
        }
        if ends {
            self.run_late();
            // A textbox opens after its turn, so it misses none.
            self.stage.get().fresh_textbox = false;
        }
        self.finish(world, traversal)
    }

    fn run_late(&mut self) {
        let stage = &self.stage;
        self.late
            .retain_mut(|script| !stage.get().scene_is_over && !resume(script));
        stage.get().scene_is_over = false;
    }

    /// The level will load the room again. Until then only angry Oshiro acts.
    fn abandon(&mut self) {
        self.stop_scripts();
        let mut stage = self.stage.get();
        stage.at_console = false;
        stage.launch_pico8 = false;
        stage.backwards = false;
        stage.cutscene = None;
        stage.awaits = None;
    }

    fn stop_scripts(&mut self) {
        self.early.clear();
        self.sways.clear();
        self.late.clear();
        self.cue = None;
        let mut stage = self.stage.get();
        stage.early.clear();
        stage.sways.clear();
        stage.late.clear();
        stage.coming = None;
        stage.textbox = None;
    }

    /// Starts what the player walks into or asks for.
    fn meet_people(&mut self) {
        let shared = self.stage.clone();
        let stage = &mut *self.stage.get();
        stage.rattle_vent();
        let scene = stage.approached();
        if !stage.machine_playing && !stage.at_console
            && let Some(at) = stage.console_position()
            && stage.body.is_some_and(|body| body.y < at.y + 16.0)
        {
            stage.machine_playing = true;
            stage.actions.push(Action::StartSound {
                voice: Voice::Pico8,
                event: crate::pico8::MACHINE,
                at,
            });
        }
        let listener = stage.update_talker();
        match scene {
            Some(scene @ (Cutscene::Hallway | Cutscene::Hallway2)) => {
                stage.queue_scene(scene, Box::pin(meet_in_hallway(shared.clone(), scene)));
            }
            Some(Cutscene::Clutter) => {
                stage.queue_scene(Cutscene::Clutter, Box::pin(discuss_clutter(shared.clone())));
            }
            Some(Cutscene::Breakdown) => {
                stage.queue_scene(Cutscene::Breakdown, Box::pin(break_down(shared.clone())));
            }
            Some(Cutscene::TheoEscape) => {
                stage.queue_scene(Cutscene::TheoEscape, Box::pin(meet_theo(shared.clone())));
            }
            _ => {}
        }
        match listener {
            Some(Listener::Lobby) => {
                stage.talker = None;
                stage.queue_scene(Cutscene::Lobby, Box::pin(meet_in_lobby(shared)));
            }
            Some(Listener::Clutter) => {
                stage.expects_talk = false;
                self.pacing = None;
                if stage.asked[stage.tidied] {
                    stage.cutscene = Some(Cutscene::ClutterTalk);
                    let flag = OPTIONAL_FLAGS[stage.tidied];
                    stage.actions.push(Action::SetFlag(flag, true));
                    stage.talker = None;
                    stage.early.push(Box::pin(chat_about_clutter(shared)));
                } else {
                    stage.queue_scene(Cutscene::Clutter, Box::pin(discuss_clutter(shared)));
                }
            }
            Some(Listener::Suite) => {
                stage.cutscene = Some(Cutscene::SuiteTalk);
                stage.early.push(Box::pin(talk_in_suite(shared)));
            }
            Some(Listener::Vents) => {
                stage.cutscene = Some(Cutscene::TheoVents);
                stage.early.push(Box::pin(talk_through_vent(shared)));
            }
            Some(Listener::Pico8) if !stage.at_console => {
                stage.at_console = true;
                let x = stage.console_position().unwrap().x as i32;
                let unlocked = stage.input.pico8_unlocked;
                stage.late.push(Box::pin(async move {
                    nested(shared.walk_to_exactly(x - 6, false)).await;
                    shared.face(Facing::Right);
                    if unlocked {
                        shared.wait(0.5).await;
                    }
                    let body = shared.body();
                    let camera = shared.get().camera;
                    shared.get().wipe = Some(Wipe {
                        percent: 0.0,
                        seconds: 1.8,
                        closing: true,
                        focus: Some(point(body.x - camera.x, body.y - camera.y - 8.0)),
                    });
                    shared.wipe_done().await;
                    shared.get().wipe = None;
                    shared.act(Action::StopSound(Voice::Pico8));
                    shared.get().machine_playing = false;
                    shared.get().launch_pico8 = true;
                    // The host suspends this level until the emulator returns.
                    shared.wait(0.25).await;
                    shared.get().at_console = false;
                    shared.act(Action::EndDummy);
                }));
            }
            Some(Listener::Pico8) => {}
            Some(Listener::Bell) => {
                let at = stage.talker.as_ref().map_or(Point::default(), |it| it.at);
                let event = "event:/game/03_resort/deskbell_again";
                stage.actions.push(sound(event, at));
            }
            None => {}
        }
        stage.mix_by_distance();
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

    /// What closes each tick, even while a scene is being skipped.
    fn finish(&self, world: &mut World, traversal: &mut Traversal) -> Vec<Action> {
        let stage = &mut *self.stage.get();
        if let Some(opening) = stage.opening.take() {
            // The suite has just the one. It may be broken already.
            let ceiling = traversal.objects().find_map(|object| match object {
                Object::DashBlock(block) => Some(block.platform),
                _ => None,
            });
            let whole = |id: &PlatformId| world.platform(*id).is_some_and(|it| it.collidable);
            if let Some(ceiling) = ceiling.filter(whole) {
                match opening {
                    Opening::Smashed => {
                        traversal.dashed_into(world, ceiling);
                    }
                    Opening::Skipped => traversal.drop_dash_block(world, ceiling),
                }
            }
        }
        stage.sync_solids(world);
        if let Some(wipe) = &mut stage.wipe {
            wipe.update();
        }
        Self::player_actions(stage, world)
    }

    /// Scene endings can run on either side of the player, or in a skip.
    fn player_actions(stage: &mut Stage, world: &World) -> Vec<Action> {
        if let (Some((x, way)), Some(body)) = (stage.settles.take(), stage.body) {
            let mut rect = body.hitbox.offset(x - body.x as i32, 0);
            match way {
                Way::Down => {
                    world.slide(&mut rect, Axis::Y, stage.bounds.height, true);
                }
                Way::Up => {
                    while world.solid_at(rect).is_some() && rect.y >= stage.bounds.y {
                        rect.y -= 1;
                    }
                }
            }
            stage.actions.push(Action::PlacePlayer((x, rect.bottom())));
        }
        if std::mem::take(&mut stage.snaps_camera) {
            stage.actions.push(Action::SnapCamera);
        }
        std::mem::take(&mut stage.actions)
    }

    /// Call this each tick instead of [`Resort::update`] while the player walks
    /// in from another room. They may come through a ghostly door, which then
    /// lets them.
    pub fn update_transition(&mut self, player: Rect, world: &mut World) {
        let stage = &mut *self.stage.get();
        for door in &mut stage.ghost_doors {
            if door.color.is_some() && door.area.overlaps(player) {
                door.set_shut(false);
            }
        }
        stage.sync_solids(world);
    }

    /// Theo, if he is crawling away. He goes on through the next rooms, so
    /// hand him to the next room's [`Resort::bring_theo`].
    pub fn take_theo(&mut self) -> Option<Theo> {
        let theo = &mut self.stage.get().theo;
        theo.take_if(|theo| theo.crawls_to.is_some())
    }

    pub fn bring_theo(&mut self, theo: Theo) {
        self.stage.get().theo.get_or_insert(theo);
    }

    /// Lets a scene that the last tick asked for begin before the level looks at
    /// the pause button, so that the pause menu offers to skip it. Its script
    /// still starts with the tick. Some begin with the room, and can be skipped
    /// before their first tick has seen the player.
    pub fn open_scene(&mut self, player: &Player, world: &World) {
        let stage = &mut *self.stage.get();
        if stage.body.is_none() {
            stage.look(player, world);
        }
        if let Some(scene) = stage.coming.take() {
            stage.cutscene = Some(scene);
        }
    }

    /// Starts to skip the running scene, as the pause menu offers. Returns
    /// false if there is none.
    pub fn skip_cutscene(&mut self) -> bool {
        let scene = {
            let stage = self.stage.get();
            stage.cutscene.filter(|_| stage.body.is_some())
        };
        let Some(scene) = scene.filter(|_| self.skip.is_none()) else {
            return false;
        };
        self.stop_scripts();
        let mut stage = self.stage.get();
        stage.anxiety = 0.0;
        stage.time_rate = 1.0;
        stage.pace = 1.0;
        self.skip = Some(Box::pin(skip(self.stage.clone(), scene)));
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

    /// Whether the player stands where they can talk to someone.
    pub fn can_talk(&self) -> bool {
        let stage = self.stage.get();
        stage.talker.as_ref().is_some_and(|talker| talker.hovered)
    }

    pub fn time_rate(&self) -> f32 {
        self.stage.get().time_rate
    }

    // For drawing. Each borrows the stage, so let go before the next update.

    /// How fast the screen's own effects run: the original's `GameRate`.
    pub fn game_rate(&self) -> f32 {
        self.stage.get().pace
    }

    pub fn prompt(&self) -> Option<Prompt> {
        let stage = self.stage.get();
        let talker = stage
            .talker
            .as_ref()
            .filter(|talker| talker.enabled && !stage.at_console)?;
        Some(Prompt {
            at: shifted(talker.at, talker.prompt.x, talker.prompt.y),
            is_lit: talker.lit,
        })
    }

    /// The lobby's prompt is `hover/resort`, a bell, and has its button 75
    /// pixels above its foot.
    pub fn prompt_is_bell(&self) -> bool {
        let stage = self.stage.get();
        let mut talkers = stage.talker.iter();
        talkers.any(|talker| talker.listener == Listener::Lobby)
    }

    /// Whether to play the player's animation in reverse.
    pub fn player_walks_backwards(&self) -> bool {
        self.stage.get().backwards
    }

    /// How far to draw the player below where they are, on a roof that sways.
    pub fn player_bob(&self) -> f32 {
        self.stage.get().player_bob
    }

    pub fn zoom(&self) -> Zoom {
        self.stage.get().zoom
    }

    /// How much the screen warps, and from where, as parts of its size.
    pub fn anxiety(&self) -> (f32, Point) {
        let stage = self.stage.get();
        (stage.anxiety.max(0.0), stage.anxiety_origin)
    }

    /// Opacity of the black over everything.
    pub fn darkness(&self) -> f32 {
        self.stage.get().wipe.map_or(0.0, Wipe::opacity)
    }

    /// All but this circle is black.
    pub fn spotlight(&self) -> Option<Spotlight> {
        self.stage.get().wipe.and_then(Wipe::spotlight)
    }

    /// Opacity of the black between the backdrops and the room, as lightning
    /// strikes.
    pub fn night(&self) -> f32 {
        self.stage.get().night
    }

    pub(crate) fn at_console(&self) -> bool {
        self.stage.get().at_console
    }

    pub(crate) fn take_pico8(&mut self) -> bool {
        std::mem::take(&mut self.stage.get().launch_pico8)
    }

    /// Whether the suite's mirror is here and still shows who is before it.
    pub fn has_reflections(&self) -> bool {
        self.stage.get().mirror.as_ref().is_some_and(|mirror| !mirror.smashed)
    }

    pub fn draw_with<T>(&self, draw: impl FnOnce(Cast<'_>) -> T) -> T {
        let stage = self.stage.get();
        draw(Cast {
            console: stage.console_position(),
            mirror: stage.mirror.as_ref(),
            bases: &stage.bases,
            doors: &stage.doors,
            trapdoors: &stage.trapdoors,
            ghost_doors: &stage.ghost_doors,
            oshiro: stage.oshiro.as_ref(),
            limelight: stage.limelight,
            theo: stage.theo.as_ref(),
            grate: stage.grate.as_ref(),
            roof: stage.roof.as_ref(),
            switch: stage.switch.as_ref(),
            badeline: stage.badeline.as_ref(),
            creatures: &stage.creatures,
            pieces: &stage.pieces,
            cabinets: &stage.cabinets,
            flyers: &stage.flyers,
            boss: stage.boss.as_ref(),
            bolt: stage.bolt.as_ref(),
            textbox: stage.textbox.as_ref(),
            // The original hides it while the screen fades for a skip.
            memo: stage.memo.as_ref().filter(|_| self.skip.is_none()),
        })
    }
}

/// What [`Resort::draw_with`] shows, back to front. The player goes in front of
/// the switch and behind Badeline.
#[derive(Clone, Copy)]
pub struct Cast<'a> {
    pub console: Option<Point>,
    pub mirror: Option<&'a Mirror>,
    pub bases: &'a [ClutterBase],
    pub doors: &'a [Door],
    pub trapdoors: &'a [Trapdoor],
    pub ghost_doors: &'a [GhostDoor],
    /// Once he is `changed`, he goes in front of all but the textbox.
    pub oshiro: Option<&'a Oshiro>,
    pub limelight: Option<Limelight>,
    pub theo: Option<&'a Theo>,
    pub grate: Option<&'a Grate>,
    pub roof: Option<&'a Roof>,
    pub switch: Option<&'a Switch>,
    pub badeline: Option<&'a Double>,
    pub creatures: &'a [Creature],
    /// Draw those that are `visible`.
    pub pieces: &'a [ClutterPiece],
    pub cabinets: &'a [Cabinet],
    pub flyers: &'a [Option<Flyer>],
    pub boss: Option<&'a Boss>,
    pub bolt: Option<&'a Bolt>,
    pub textbox: Option<&'a Textbox>,
    pub memo: Option<&'a Memo>,
}

async fn lift_trapdoor(stage: Shared, index: usize) {
    let turn = |lifted: bool, clip: &'static Clip| {
        let trapdoor = &mut stage.get().trapdoors[index];
        trapdoor.lifted = lifted;
        trapdoor.animation = Animation::new(clip);
    };
    for clip in [&TRAPDOOR_LIFT, &TRAPDOOR_DROP] {
        turn(true, clip);
        nested(async {
            while !stage.get().trapdoors[index].animation.done {
                frame().await;
            }
        })
        .await;
        if std::ptr::eq(clip, &TRAPDOOR_LIFT) {
            stage.wait(0.1).await;
        }
    }
    turn(false, &TRAPDOOR_OPEN);
}

/// The resort's roofs, bridge columns and broken lift are pictures that the
/// player can stand on, and so is the Ridge's bridge. Other chapters use them too.
pub fn place_solid_decal(decal: &Decal, room: maps::Rect, world: &mut World) {
    let texture = decal.texture.to_ascii_lowercase();
    let name = match texture.strip_prefix("decals/3-resort/") {
        Some(name) => name,
        None if texture == "decals/4-cliffside/bridge_a" => "bridge",
        None => return,
    };
    let boxes: &[(i32, i32, i32, i32)] = match name {
        "roofcenter" | "roofcenter_b" | "roofcenter_c" | "roofcenter_d" => &[(-8, -4, 16, 8)],
        "roofedge" | "roofedge_b" | "roofedge_c" | "roofedge_d" if decal.scale.x < 0.0 => {
            &[(0, -4, 8, 8)]
        }
        "roofedge" | "roofedge_b" | "roofedge_c" | "roofedge_d" => &[(-8, -4, 8, 8)],
        "bridgecolumntop" => &[(-8, -8, 16, 8), (-5, 0, 10, 8)],
        "bridgecolumn" => &[(-5, -8, 10, 16)],
        "brokenelevator" => &[(-16, -20, 32, 48)],
        "bridge" => &[(-24, 0, 48, 8)],
        _ => return,
    };
    let sound = match name {
        "roofcenter" | "roofcenter_b" | "roofcenter_c" | "roofcenter_d" | "roofedge"
        | "roofedge_b" | "roofedge_c" | "roofedge_d" => 14,
        "brokenelevator" => 22,
        _ => 8,
    };
    let (x, y) = (
        room.x + decal.position.x as i32,
        room.y + decal.position.y as i32,
    );
    for &(left, top, width, height) in boxes {
        let id = world.add_solid(Rect::new(x + left, y + top, width, height));
        world.set_surface_sound(id, sound);
    }
}

impl Stage {
    fn add_boss(&mut self, boss: Boss) {
        self.anxiety_origin = point(1.0, 0.5);
        self.boss = Some(boss);
    }

    /// Puts one of the map's entities in the room, if it is of this story.
    fn place(
        &mut self,
        entity: &Entity,
        flag: &dyn Fn(&str) -> bool,
        world: &mut World,
        player: Option<Rect>,
    ) {
        let room = self.bounds;
        let at = shifted(entity.position, room.x as f32, room.y as f32);
        let area = Rect::new(at.x as i32, at.y as i32, entity.width, entity.height);
        let kind = entity.attributes.text("type");
        let color = Clutter::named(kind.as_deref().unwrap_or("Green"));
        match entity.name.as_str() {
            "picoconsole" if self.a_side && self.room == "11-a" => {
                self.talker = Some(Talker::new(Listener::Pico8, at));
            }
            "npc" => {
                let name = entity.attributes.text("npc").unwrap_or_default();
                self.place_npc(&name, entity, at, flag, world);
            }
            "redBlocks" => self.place_clutter(Clutter::Red, area, world),
            "greenBlocks" => self.place_clutter(Clutter::Green, area, world),
            "yellowBlocks" => self.place_clutter(Clutter::Yellow, area, world),
            "colorSwitch" => {
                let Some(color) = color else { return };
                let rect = Rect::new(area.x, area.y, 32, 16);
                let platform = world.add_solid(rect);
                world.set_surface_sound(platform, 21);
                let mut switch = Switch {
                    position: at,
                    color,
                    scale_x: 1.0,
                    light: (32.0, 64.0),
                    is_pressed: false,
                    animation: Animation::new(&SWITCH_IDLE),
                    platform,
                    rest_y: at.y,
                    speed: 0.0,
                    stood_on: false,
                };
                if self.cleared[color as usize] {
                    switch.press(world);
                }
                self.switch = Some(switch);
            }
            "clutterCabinet" => self.cabinets.push(Cabinet {
                position: at,
                animation: Animation::new(&CABINET_IDLE),
                open: false,
            }),
            "clutterDoor" => {
                let Some(color) = color else { return };
                let shut = self.is_locked(color);
                self.place_ghost_door(area, Some(color), shut, world);
            }
            "oshirodoor" => {
                let area = Rect::new(area.x, area.y, 32, 32);
                self.place_ghost_door(area, None, !flag(LOBBY_FLAG), world);
            }
            "resortmirror" => self.mirror = Some(Mirror::new(at, flag(SUITE_FLAG))),
            "resortRoofEnding" => self.place_roof(at, entity.width, flag, world),
            "friendlyGhost" => {
                let waits = self.room == ROOF_ROOM && !flag(ROOF_FLAG);
                if waits || flag(ENDING_FLAG) {
                    return;
                }
                let mut boss = Boss::new(at, false);
                if let Some(player) = player {
                    boss.position.y = Boss::height(player, room);
                }
                self.add_boss(boss);
            }
            "door" => self.doors.push(Door::new(at, kind.as_deref())),
            "trapdoor" => self.trapdoors.push(Trapdoor::new(at)),
            "spinner" => self.creatures.push(Creature {
                id: entity.id,
                position: at,
                scale: 1.0,
                visible: true,
                home: at,
            }),
            _ => {}
        }
    }

    fn place_clutter(&mut self, color: Clutter, area: Rect, world: &mut World) {
        let platform = world.add_solid(area);
        world.set_surface_sound(platform, color.surface());
        self.bases.push(ClutterBase {
            area,
            color,
            block: Block {
                platform,
                solid: !self.cleared[color as usize],
            },
        });
    }

    fn place_ghost_door(
        &mut self,
        area: Rect,
        color: Option<Clutter>,
        shut: bool,
        world: &mut World,
    ) {
        let platform = world.add_solid(area);
        world.set_surface_sound(platform, 20);
        self.ghost_doors.push(GhostDoor {
            area,
            visible: shut,
            color,
            animation: Animation::new(&GHOST_DOOR_IDLE),
            wiggle: Wiggle::new(0.6, 3.0),
            block: Block {
                platform,
                solid: shut,
            },
        });
    }

    fn place_roof(
        &mut self,
        at: Point,
        width: i32,
        flag: &dyn Fn(&str) -> bool,
        world: &mut World,
    ) {
        let tile = |image, x: i32| RoofTile {
            image,
            offset: point((x + 8) as f32, 4.0),
            rotation: 0.0,
        };
        let mut tiles = vec![tile("decals/3-resort/roofEdge_d", 0)];
        let mut x = 0;
        while x < width {
            let image = [
                "decals/3-resort/roofCenter",
                "decals/3-resort/roofCenter_b",
                "decals/3-resort/roofCenter_c",
                "decals/3-resort/roofCenter_d",
            ][self.random.below(4)];
            tiles.push(tile(image, x));
            x += 16;
        }
        tiles.push(tile("decals/3-resort/roofEdge", x));
        let area = Rect::new(at.x as i32, at.y as i32, width, 2);
        self.roof = Some(Roof {
            position: at,
            shake: Point::default(),
            tiles,
            width: width as f32,
            block: Block {
                platform: world.add_solid(area),
                solid: true,
            },
            shaking: 0.0,
            blows: 0,
            falling: false,
        });
        if !flag(ENDING_FLAG) {
            self.cutscene = Some(Cutscene::Ending);
            self.actions.push(Action::CompleteArea);
        }
    }

    fn place_npc(
        &mut self,
        name: &str,
        entity: &Entity,
        at: Point,
        flag: &dyn Fn(&str) -> bool,
        world: &World,
    ) {
        match name {
            "oshiro_03_lobby" => {
                self.bell = Some(shifted(at, -14.0, 0.0));
                let met = flag(LOBBY_FLAG);
                self.actions.push(Action::SetMusic {
                    event: met.then_some("event:/music/lvl3/explore"),
                    progress: met.then_some(1),
                });
                if !met {
                    let mut oshiro = Oshiro::new(at, -1.0);
                    oshiro.visible = false;
                    oshiro.glow = None;
                    self.oshiro = Some(oshiro);
                    self.talker = Some(Talker::new(Listener::Lobby, at));
                }
            }
            "oshiro_03_hallway" if !flag(HALLWAY_FLAG) => {
                self.oshiro = Some(Oshiro::new(at, -1.0));
                self.awaits = Some(Cutscene::Hallway);
            }
            "oshiro_03_hallway2" if !flag(HALLWAY_2_FLAG) => {
                self.oshiro = Some(Oshiro::new(at, -1.0));
                self.awaits = Some(Cutscene::Hallway2);
                self.lighting_add = 0.15;
                self.actions.push(Action::SetLightingAdd(0.15));
            }
            "oshiro_03_bigroom" if !flag(FINISHED_FLAG) => {
                self.tidied = self.cleared.iter().filter(|cleared| **cleared).count();
                let home = match self.tidied {
                    0 => at,
                    tidied => {
                        let node = entity.nodes[tidied - 1];
                        shifted(node, self.bounds.x as f32, self.bounds.y as f32)
                    }
                };
                self.home = home;
                self.expects_talk = self.tidied == 0;
                let mut oshiro = Oshiro::new(home, clutter_side(self.tidied) as f32);
                let chatted = OPTIONAL_FLAGS.get(self.tidied).map(|it| flag(it));
                if self.tidied == 0 && self.asked[0] && chatted == Some(false) {
                    oshiro.animation.play(&OSHIRO_ON_GROUND);
                }
                self.oshiro = Some(oshiro);
                match chatted {
                    None => self.awaits = Some(Cutscene::Clutter),
                    Some(true) => {}
                    Some(false) => self.talker = Some(Talker::new(Listener::Clutter, home)),
                }
            }
            "oshiro_03_breakdown" if !flag(BREAKDOWN_FLAG) => {
                self.oshiro = Some(Oshiro::new(at, 1.0));
                self.awaits = Some(Cutscene::Breakdown);
            }
            "oshiro_03_suite" => {
                let mut oshiro = Oshiro::new(at, 1.0);
                let mut talker = Talker::new(Listener::Suite, at);
                if flag(SUITE_FLAG) {
                    oshiro.animation.play(&OSHIRO_ON_GROUND);
                } else {
                    talker.enabled = false;
                    self.cutscene = Some(Cutscene::Suite);
                }
                self.oshiro = Some(oshiro);
                self.talker = Some(talker);
            }
            "oshiro_03_rooftop" if !flag(ROOF_FLAG) => {
                let mut oshiro = Oshiro::new(at, 1.0);
                oshiro.visible = false;
                oshiro.shy = false;
                self.oshiro = Some(oshiro);
                self.cutscene = Some(Cutscene::Rooftop);
            }
            "theo_03_escaping" if !flag(THEO_FLAG) => {
                // He stands right at the wall with the vent.
                let mut rect = Rect::new(at.x as i32 - 4, at.y as i32 - 8, 8, 8);
                world.slide(&mut rect, Axis::X, self.bounds.width, false);
                self.vent_x = (rect.x + 4) as f32;
                let mut theo = Theo::new(point(self.vent_x, at.y));
                theo.offset.x = -4.0;
                theo.shines = true;
                theo.animation.play(&THEO_GO_TO_VENT);
                self.grate = Some(Grate::new(shifted(theo.position, 4.0, -8.0), false));
                self.theo = Some(theo);
                self.awaits = Some(Cutscene::TheoEscape);
            }
            "theo_03_vents" if !flag(VENTS_TALKED_FLAG) => {
                let mut theo = Theo::new(at);
                theo.visible = false;
                theo.scale = point(-1.0, -1.0);
                self.theo = Some(theo);
                if flag(VENTS_APPEARED_FLAG) {
                    self.show_theo_in_vent();
                } else {
                    self.vent_dust = Some(0.0);
                    self.grate = Some(Grate::new(at, true));
                }
            }
            _ => {}
        }
    }
}
