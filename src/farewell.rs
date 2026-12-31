//! Farewell's story: the grave and the time swap before it, the flight to the
//! moon, the locked hub, both flights with the bird, Badeline's help, the last
//! room, the last launch, the talk with Granny and the ending.
//!
//! [`Farewell`] is the story of one room. Make a new one with
//! [`Farewell::load`] whenever a room loads, do its first actions with
//! [`Farewell::take_actions`], and then, every tick that is not frozen:
//!
//! 1. Call [`Farewell::before_player`] and do what each [`Action`] says.
//! 2. Unless [`Farewell::directs_player`] or [`Farewell::skipping`], call
//!    `Player::update`, move the camera and apply the room's edges.
//! 3. Call [`Farewell::update`], and again do what each action says.
//! 4. Move the platforms, and call [`Farewell::platforms_moved`]. While
//!    [`Farewell::player_in_front`], do both between steps 1 and 2 instead,
//!    as the player then updates after the platforms.
//!
//! Two calls, because some of the original's entities update before the player
//! and some after, and the scenes' timing hangs on it. The level also asks:
//!
//! - [`Farewell::skipping`]: while true, nothing else in the level moves.
//! - [`Farewell::in_cutscene`]: the pause menu offers a skip, not a retry.
//! - [`Farewell::can_talk`]: a press of Talk must not also dash or jump.
//! - [`Farewell::time_rate`]: how fast everything else runs.
//!
//! Most scenes start from the map's triggers. Pass those events to
//! [`Farewell::begin`]. The moon berry, the golden berry and the checkpoints
//! are entities like any others, and `entities.rs` has them. The moon berry's
//! route ends in [`Action::Teleport`] to Granny, as the route without it does,
//! and the golden berry leads through one more room first.
//!
//! Badeline's orbs are here in full, not only the last ones, because the
//! scenes hide, stop and bring them.
//!
//! As in the Prologue, `async` functions that [`resume`] steps once a tick
//! stand in for the original's coroutines, so that each takes as many frames.
//! Here they belong to entities that update in the original's order: from the
//! back to the front, and then in the order they came.

pub(crate) mod sky;

use std::cell::{Cell, RefCell, RefMut};
use std::collections::{BTreeMap, HashSet};
use std::f32::consts::{PI, TAU};
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use crate::motion::Tour;
use crate::dialog::{
    self, Color, Host, Language, Layout, Metrics, Portrait, SaveField, Text, Textbox,
};
use crate::entities::Effect;
use crate::maps::{self, Point, Room};
use crate::player::{Facing, Player, State, Vec2, vec2};
use crate::prologue::{Portraits, Pose, Zoom};
use crate::runtime::{Once, Routine, DELTA, calc};
use crate::save::SaveData;
use crate::solids::{Actor, Axis, PlatformId, PlatformKind, Rect, World};
use crate::triggers::{Event, GlitchLength, Prompt};

pub(crate) mod glitch;

pub const FUTURE_ROOM: &str = "intro-01-future";
pub const PAST_ROOM: &str = "intro-00-past";
/// Where the player meets Granny.
pub const GRANNY_ROOM: &str = "end-granny";
/// Where the last launch leads with the golden berry.
pub const GOLDEN_ROOM: &str = "end-golden";
/// The ending plays over this room.
pub const ENDING_ROOM: &str = "end-cinematic";
/// Plays from when Badeline helps. See [`Action::PlayCassetteMusic`].
pub const CASSETTE_MUSIC: &str = "event:/new_content/music/lvl10/cassette_rooms";

const GRAVE_FLAG: &str = "gravestone";
const MOON_FLAG: &str = "moon_intro";
const HUB_FLAG: &str = "hub_intro";
const MISSED_FLAG: &str = "MissTheBird";
const HELPED_FLAG: &str = "badeline_helps";

const PART_THREE: &str = "event:/new_content/music/lvl10/part03";
const VOID_SPIRAL: &str = "event:/new_content/env/10_voidspiral";
const RECONCILIATION: &str = "event:/new_content/music/lvl10/reconciliation";
const GRANNY_MUSIC: &str = "event:/new_content/music/lvl10/granny_farewell";
const ENDING_MUSIC: &str = "event:/new_content/music/lvl10/cinematic/end";

const WALK_SPEED: f32 = 64.0;

/// Depths of the original, where more is further back.
const BEHIND_ALL: i32 = 10010;
const SKY: i32 = 8900;
const NEAR: i32 = -8500;
const TOP: i32 = -1_000_000;

// ---------------------------------------------------------------------------
// What goes in and out
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Line {
    Grave,
    FlyToMoon,
    Landing,
    MissBird,
    CatchBird,
    HelpingHand,
    LastRoom,
    LastRoomAgain,
    LastBoost,
    Farewell,
    Ending,
    FakeHeart,
    KeepGoing,
    DebugMode,
}

/// Dialog keys, in the order of [`Line`]. The original has the last line in
/// its code and not in its files.
const LINES: [&str; 13] = [
    "CH9_GRAVESTONE",
    "CH9_FLYING_TO_THE_MOON",
    "CH9_LANDING",
    "CH9_MISS_THE_BIRD",
    "CH9_CATCH_THE_BIRD",
    "CH9_HELPING_HAND",
    "CH9_LAST_ROOM",
    "CH9_LAST_ROOM_ALT",
    "CH9_LAST_BOOST",
    "CH9_FAREWELL",
    "CH9_END_CINEMATIC",
    "CH9_FAKE_HEART",
    "CH9_KEEP_GOING",
];
const DEBUG_MODE: &str = "{portrait GRANNY right mock} I see you have discovered Debug Mode.";

/// The chapter's words in the player's language, laid out once.
pub struct Texts {
    lines: Vec<Text>,
}

impl Texts {
    /// `metrics` and `line_height` are those of the language's font.
    pub fn new(
        language: &Language,
        metrics: &dyn Metrics,
        line_height: i32,
        save: Option<SaveField<'_>>,
    ) -> dialog::Result<Texts> {
        let (lines, width) = Textbox::page_size(line_height);
        let words = LINES.iter().map(|key| language.get(key));
        Ok(Texts {
            lines: words
                .chain([DEBUG_MODE])
                .map(|text| {
                    let layout = Layout {
                        language,
                        metrics,
                        max_line_width: width,
                        lines_per_page: Some(lines),
                        start_fade: 0.0,
                        color: Color::LIGHT_GRAY,
                        save,
                        // Only `{%}` text draws from this. The chapter has none.
                        random: &mut |_| 0,
                    };
                    Text::parse(text, layout)
                })
                .collect::<dialog::Result<_>>()?,
        })
    }
}

/// What the level knows at the start of a tick.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Input {
    /// Confirm went down this tick.
    pub confirm: bool,
    /// Cancel went down this tick. It turns the textbox's pages too.
    pub cancel: bool,
    /// The buffered Talk press is still live.
    pub talk: bool,
    pub jump_held: bool,
    /// What the player's sprite plays. It goes on until a scene changes it.
    pub animation: &'static str,
    /// Top left of the view.
    pub camera: Point,
    /// How far, in pixels, the view looks past the player.
    pub camera_offset: Point,
    /// Seconds that the level has run, counting this tick.
    pub clock: f32,
    /// The room still has lightning.
    pub has_lightning: bool,
    /// A golden berry follows the player.
    pub has_golden: bool,
    /// Where the cassette blocks' music is. 0 without any.
    pub sixteenth_note: i32,
    /// The game is being saved. The ending waits for it.
    pub is_saving: bool,
    /// The settings turn flashes off.
    pub disable_flashes: bool,
}

/// How the player comes into the room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrival {
    /// Looks around first, as when the chapter starts.
    Start,
    /// Walks or flies in from the next room.
    Transition,
    /// By [`Action::Teleport`] without the golden berry. The level runs one
    /// more tick at once, before the room first shows.
    Carried,
    /// As [`Arrival::Carried`], but still in the summit launch that took them
    /// out of the golden room. That one more tick moves them as such, by four
    /// pixels up and a third of one to the right, and then they stop.
    Thrown,
    /// By [`Action::Teleport`] with the golden berry, and one more tick too.
    Launched,
    /// By [`Action::SwapRoom`].
    Swapped,
    /// By a respawn, or any other way.
    Other,
}

impl Arrival {
    /// By [`Action::Teleport`], however the player was moving.
    fn is_teleport(self) -> bool {
        matches!(self, Arrival::Carried | Arrival::Thrown | Arrival::Launched)
    }
}

/// A sound that something later moves, changes or stops. One of each plays.
/// Stop them all when the room goes, but for [`Voice::LastBoost`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Voice {
    Bird,
    /// The bird that carries the player off.
    Crash,
    CrashMusic,
    HubBird,
    /// The lock that appears first is 1.
    Lock(u8),
    Landing,
    Boost,
    LastBoost,
    Dissipate,
    EndingIntro,
    EndingAmbience,
}

/// Sets of changes to the mix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Snapshot {
    /// `snapshot:/game_10_bird_wings_silenced`
    SilentWings,
    /// `snapshot:/game_10_granny_clouds_dialogue`
    GrannyClouds,
    /// `snapshot:/game_10_golden_room_flavour`
    GoldenRoom,
}

/// The original's particle types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Particle {
    /// `BadelineOldsite.P_Vanish`
    Vanish,
    /// `Player.P_Split`
    Split,
    /// `ParticleTypes.Dust`, rising.
    Dust,
    /// The same, in front of everything.
    DustInFront,
    /// `BirdNPC.P_Feather`
    Feather,
    /// `FlingBird.P_Feather`, behind everything.
    FlingFeather,
    /// `BadelineBoost.P_Ambience`, behind everything.
    BoostGlow,
    /// `BadelineBoost.P_Move`, in front of everything.
    BoostMove,
}

/// Something for the level to do, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Sounds, screen shake and freezes, as for entities.
    Effect(Effect),
    /// The sprite updates before DummyUpdate, even with auto-animation off.
    AdvancePlayerSprite(f32),
    /// A script owns this turn. Carry its motion and the ground sampled
    /// before movement back to the player, including the last turn.
    PosePlayer {
        pose: Pose,
        /// Only a new Play request can replace the live sprite.
        play: bool,
        state: State,
        remainder: Vec2,
        on_ground: bool,
    },
    /// The player's own opening step and turns.
    StartThinking,
    /// A scene returns the player to normal without changing their speed.
    FreePlayer,
    /// `Player::badeline_launch`, once the player is posed.
    BadelineLaunch {
        at_x: f32,
    },
    /// `Player::summit_launch`, once the player is posed.
    SummitLaunch {
        at_x: f32,
    },
    SetDashes(i32),
    /// Set how many dashes the player can have, in the session too.
    SetMaxDashes(i32),
    RefillStamina,
    DropHeld,
    ThrowHeld,
    /// Put the view's top left corner here.
    MoveCamera(Point),
    /// Look this far past the player from now on.
    OffsetCamera(Point),
    /// Badeline's orb no longer holds the camera back.
    UnlockCamera,

    StartSound {
        voice: Voice,
        event: &'static str,
        at: Point,
    },
    MoveSound {
        voice: Voice,
        at: Point,
    },
    SetSoundParameter {
        voice: Voice,
        name: &'static str,
        value: f32,
    },
    /// Harmless if it has ended.
    StopSound(Voice),
    /// A sound at part of its volume.
    FaintSound {
        event: &'static str,
        at: Point,
        volume: f32,
    },
    /// Cut every sound in `bus:/gameplay_sfx`.
    StopGameplaySounds,
    SetSnapshot(Snapshot, bool),
    /// Change the music, or stop it, without telling the session.
    PlayMusic(Option<&'static str>),
    /// The same, but only if none plays.
    PlayMusicInSilence(&'static str),
    /// Change the ambience, or stop it, without telling the session.
    PlayAmbience(Option<&'static str>),
    SetMusicParameter(&'static str, f32),
    /// Give the session this music, and this ambience if any, and play what
    /// the session says.
    SetMusic {
        music: &'static str,
        ambience: Option<&'static str>,
    },
    /// Give the session [`CASSETTE_MUSIC`] and play it from this
    /// `sixteenth_note`. Then set the session's own `sixteenth_note` to 7.
    PlayCassetteMusic {
        sixteenth_note: i32,
    },
    /// Stop the cassette blocks and finish their music.
    StopCassetteBlocks,

    SetFlag(String, bool),
    /// Never load this entity of the room again in this session.
    DoNotLoad(i32),
    /// Change the colours at once.
    SetColorGrade(&'static str),
    /// Change them bit by bit, all of it in 1 / `speed` seconds.
    FadeColorGrade {
        grade: &'static str,
        speed: f32,
    },
    /// How much the picture tears.
    Glitch(f32),
    /// The glitch's Toggle: force the backdrops tagged `blackhole`.
    GlitchForce(bool),
    /// The glitch's Fade: set the opacity of every backdrop tagged `blackhole`.
    GlitchFade {
        value: f32,
        max: bool,
    },
    /// Force the backdrops tagged `blackhole` to show, or no longer.
    ShowBlackHole(bool),
    /// Set off the room's own background glitch, unless it already went off.
    GlitchBackground {
        length: GlitchLength,
        stays: bool,
    },
    /// Set the black hole's direction to -2.5, its strength to high at once,
    /// its centre's y offset to 100 and its offset's y offset to -50.
    LaunchBlackHole,
    /// Opacity of the foreground's parallax backdrops tagged `blackhole`.
    FadeBlackHoleFront(f32),
    /// Force the backdrops tagged `bright` to show, at this opacity.
    ShowBright(f32),
    /// Fade in the void on the way to the moon. Snow and the foreground's
    /// parallax show at 1 less this, bloom gains a tenth of it, and the
    /// background's parallax goes up by 25 pixels times this.
    FadeSky(f32),
    /// `Triggers::quake_at`
    Quake(f32),
    /// Lightning checks its session flag again, and goes at once if it is off.
    CheckLightning,
    /// White over the whole screen.
    Flash {
        opacity: f32,
        player_in_front: bool,
    },
    /// A ring that distorts the view, growing over `seconds`.
    Burst {
        at: Point,
        seconds: f32,
        radius: (f32, f32),
        strength: f32,
    },
    /// The white ring that speed leaves, here straight up.
    SpeedRing(Point),
    /// Emit `count` particles within `spread` of `at`, on both sides.
    Particles {
        kind: Particle,
        count: u32,
        at: Point,
        spread: Point,
    },
    /// Leave an afterimage of Badeline's orb.
    BoostTrail,
    /// This image falls apart pixel by pixel, and drifts right.
    Disperse {
        image: Image,
        at: Point,
        mirrored: bool,
    },
    /// Play the `appear` of this lock block, and its dust after 0.25 seconds.
    AppearLock(i32),
    /// Play the `appear` of the room's booster, with its sound and dust.
    AppearBooster,
    RaiseFinalFlag,

    /// Drop whatever fades the screen in or out now.
    CancelWipe,
    /// Open the screen with the chapter's own wipe, in black.
    OpenWithChapterWipe,
    /// The next move between rooms takes this long.
    SetTransitionSeconds(f32),
    AllowRetry(bool),
    StopTimer,
    HideTimer,
    DisableSaveQuit,
    LockPause(bool),
    /// Store the chapter as complete. It goes on for now.
    RegisterCompletion,
    EarnFarewell,
    AutoSave,

    /// At the end of this tick, load the room with this arrival. Keep the
    /// berries that follow the player. The respawn point is the spawn nearest
    /// the room's top left corner, where the player goes. With
    /// [`Arrival::Carried`] and [`Arrival::Thrown`] they stay as they are
    /// otherwise, with their state, speed and remainder, and with
    /// [`Arrival::Launched`] they come anew, flying up as into a chapter. Then
    /// centre the camera on them, and run one more tick at once.
    Teleport {
        room: &'static str,
        arrival: Arrival,
    },
    /// At the end of this tick, load the room with [`Arrival::Swapped`]. The
    /// player and the camera stay where they are as seen from the room's top
    /// left corner. The session is `dreaming` from now on, and its respawn
    /// point is the spawn nearest that corner. The same player rejoins at
    /// the next scene update, after the room's entities.
    SwapRoom(&'static str),
    /// The screen is dark. Complete the area with neither a wipe nor its usual
    /// screen, and leave.
    CompleteArea,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cutscene {
    /// Granny, where only Debug Mode leads.
    DebugMode,
    Grave,
    FlyToMoon,
    Moon,
    Hub,
    MissBird,
    CatchBird,
    BadelineHelps,
    LastRoom {
        first: bool,
    },
    LastLaunch,
    Farewell,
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
    let away = distance(from, to);
    if away <= step {
        to
    } else {
        lerp_point(from, to, step / away)
    }
}

fn point(x: f32, y: f32) -> Point {
    Point { x, y }
}

fn shifted(at: Point, x: f32, y: f32) -> Point {
    point(at.x + x, at.y + y)
}

fn floor(at: Point) -> Point {
    point(at.x.floor(), at.y.floor())
}

/// Without the fractions, as C# casts do.
fn whole(at: Point) -> Point {
    point(at.x.trunc(), at.y.trunc())
}

fn distance(from: Point, to: Point) -> f32 {
    (to.x - from.x).hypot(to.y - from.y)
}

fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    from + (to - from) * amount
}

fn lerp_point(from: Point, to: Point, amount: f32) -> Point {
    point(lerp(from.x, to.x, amount), lerp(from.y, to.y, amount))
}

/// How far `value` is between `from` and `to`, from 0 to 1.
fn part(value: f32, from: f32, to: f32) -> f32 {
    ((value - from) / (to - from)).clamp(0.0, 1.0)
}

/// A point of the curve that `control` pulls towards itself.
fn curve(from: Point, to: Point, control: Point, amount: f32) -> Point {
    let rest = 1.0 - amount;
    let mix =
        |a: f32, b: f32, c: f32| rest * rest * a + 2.0 * rest * amount * c + amount * amount * b;
    point(mix(from.x, to.x, control.x), mix(from.y, to.y, control.y))
}

fn quad_out(t: f32) -> f32 {
    1.0 - (1.0 - t) * (1.0 - t)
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

fn sine_in(t: f32) -> f32 {
    1.0 - (PI / 2.0 * t).cos()
}

fn sine_out(t: f32) -> f32 {
    (PI / 2.0 * t).sin()
}

fn sine_in_out(t: f32) -> f32 {
    -(PI * t.clamp(0.0, 1.0)).cos() / 2.0 + 0.5
}

/// Goes past the end and comes back.
fn back_out(t: f32) -> f32 {
    let t = 1.0 - t;
    1.0 - t * t * (2.70158 * t - 1.70158)
}

/// Pulls back far before it goes.
fn big_back_in(t: f32) -> f32 {
    t * t * (4.0 * t - 3.0)
}

fn big_back_out(t: f32) -> f32 {
    1.0 - big_back_in(1.0 - t)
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

/// Whether a value passed a multiple of `interval` on its way from `before`.
fn passed(value: f32, before: f32, interval: f32) -> bool {
    (before / interval) as i32 != (value / interval) as i32
}

/// Everything left to chance, which the original draws from generators seeded
/// by the clock. A fixed seed keeps replays exact. This is xorshift.
#[derive(Clone)]
struct Random(u32);

impl Random {
    /// A whole number below `end`.
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as usize % end
    }

    fn shake(&mut self) -> Point {
        // `Calc.shakeVectorOffsets`: standing still is the least likely.
        let mut offset = || [-1.0, -1.0, 0.0, 1.0, 1.0][self.below(5)];
        point(offset(), offset())
    }
}

/// A sway that starts at 1 and dies down.
#[derive(Clone, Copy)]
struct Wiggle {
    seconds: f32,
    frequency: f32,
    time: f32,
}

impl Wiggle {
    /// The next value, with a last 0 as it ends.
    fn update(&mut self, delta: f32) -> Option<f32> {
        if self.time >= self.seconds {
            return None;
        }
        self.time += delta;
        let left = (1.0 - self.time / self.seconds).max(0.0);
        Some((TAU * self.frequency * self.time).cos() * left)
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
    /// What may follow, each as likely. Without any, the last image stays.
    next: &'static [&'static Clip],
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
    ($($name:ident: $path:literal, $delay:literal, $frames:expr $(, $next:ident)*;)*) => {
        $(static $name: Clip = Clip {
            path: $path,
            delay: $delay,
            frames: &$frames,
            next: &[$(&$next),*],
        };)*
    };
}

clips! {
    BIRD_IDLE: "characters/bird/crow", 1.0, [0], BIRD_IDLE, BIRD_PECK;
    BIRD_CROAK: "characters/bird/crow", 0.08, run::<14>(0), BIRD_IDLE;
    BIRD_PECK: "characters/bird/crow", 0.08, run::<13>(14), BIRD_IDLE;
    BIRD_JUMP: "characters/bird/crow", 0.08, run::<7>(29), BIRD_FLY;
    BIRD_FALL: "characters/bird/crow", 0.07, run::<3>(42), BIRD_FALL;
    BIRD_FLY: "characters/bird/fly", 0.1, [3, 0, 1, 2], BIRD_FLY;
    BIRD_HOVER: "characters/bird/hover", 0.1, run::<6>(0), BIRD_HOVER;
    BIRD_STRUGGLE: "characters/bird/hoverStressed", 0.07, run::<6>(0), BIRD_STRUGGLE;
    BIRD_FLY_UP: "characters/bird/flyup", 0.1, run::<16>(0), BIRD_FLY_UP;
    BIRD_GLIDE_UP: "characters/bird/flyup", 0.1, run::<6>(10), BIRD_GLIDE_UP;
    BIRD_ROLL: "characters/bird/flyup", 0.1, run::<16>(0), BIRD_GLIDE_UP;
    BIRD_HURT: "characters/bird/hurt", 0.06, run::<22>(0);
    BIRD_RECOVER: "characters/bird/recover", 0.085, run::<8>(0);

    GRANNY_IDLE: "characters/oldlady/idle", 0.15, run::<12>(0), GRANNY_IDLE;
    GRANNY_WALK: "characters/oldlady/walk", 0.1, run::<8>(0), GRANNY_WALK;
    GRANNY_LAUGH: "characters/oldlady/laugh", 0.1, run::<4>(0), GRANNY_LAUGH;

    BOOST_IDLE: "objects/badelineboost/idle", 0.08, run::<6>(0),
        BOOST_IDLE, BOOST_IDLE, BOOST_IDLE, BOOST_IDLE, BOOST_IDLE,
        BOOST_IDLE, BOOST_IDLE, BOOST_IDLE, BOOST_IDLE, BOOST_IDLE,
        BOOST_FLASH, BOOST_FLASH, BOOST_BLINK;
    BOOST_FLASH: "objects/badelineboost/idle", 0.08, run::<6>(6), BOOST_IDLE;
    BOOST_BLINK: "objects/badelineboost/idle", 0.08, run::<14>(12), BOOST_IDLE;
}

/// An image of the gameplay atlas: its prefix and frame, for `Atlas::frame`.
pub type Image = (&'static str, usize);

/// Something that plays a [`Clip`].
#[derive(Clone)]
struct Sprite {
    clip: &'static Clip,
    frame: usize,
    timer: f32,
    done: bool,
    rate: f32,
    scale: (f32, f32),
    /// Its image changed since something last listened for that.
    changed: bool,
}

impl Sprite {
    fn new(clip: &'static Clip) -> Sprite {
        Sprite {
            clip,
            frame: 0,
            timer: 0.0,
            done: false,
            rate: 1.0,
            scale: (1.0, 1.0),
            changed: false,
        }
    }

    fn plays(&self, clip: &'static Clip) -> bool {
        std::ptr::eq(self.clip, clip) && !self.done
    }

    /// Goes on if the clip already plays.
    fn play(&mut self, clip: &'static Clip) {
        if !self.plays(clip) {
            self.changed |= self.image() != (clip.path, clip.frames[0]);
            self.clip = clip;
            self.frame = 0;
            self.timer = 0.0;
            self.done = false;
        }
    }

    fn update(&mut self, delta: f32, random: &mut Random) {
        if self.done {
            return;
        }
        self.timer += delta * self.rate;
        if self.timer < self.clip.delay {
            return;
        }
        self.timer -= self.clip.delay;
        if self.frame + 1 < self.clip.frames.len() {
            self.frame += 1;
        } else if self.clip.next.is_empty() {
            self.done = true;
            return;
        } else {
            self.clip = match self.clip.next {
                [only] => only,
                several => several[random.below(several.len())],
            };
            self.frame = 0;
        }
        self.changed = true;
    }

    fn image(&self) -> Image {
        (self.clip.path, self.clip.frames[self.frame])
    }
}

// ---------------------------------------------------------------------------
// The player
// ---------------------------------------------------------------------------

/// The player as the scripts see them, whoever moves them.
#[derive(Clone, Copy)]
struct Body {
    /// The middle of the feet.
    position: Point,
    hitbox: Rect,
    hurtbox: Rect,
    facing: Facing,
    speed: Vec2,
    /// The part of a pixel not moved yet.
    remainder: [f32; 2],
    on_ground: bool,
    /// What their sprite plays.
    animation: &'static str,
    holding: bool,
    /// Free to walk, jump and talk.
    in_control: bool,
    dead: bool,
}

impl Body {
    fn look(player: &Player, animation: &'static str) -> Body {
        let (x, y) = player.position();
        let remainder = player.remainder();
        let rect = |it: crate::player::Rect| Rect::new(it.x, it.y, it.width, it.height);
        Body {
            position: point(x as f32, y as f32),
            hitbox: rect(player.hitbox()),
            hurtbox: rect(player.hurtbox()),
            facing: player.facing,
            speed: player.speed,
            remainder: [remainder.x, remainder.y],
            on_ground: player.on_ground(),
            animation,
            holding: player.holding().is_some(),
            in_control: player.state() == State::Normal,
            dead: player.state() == State::Dead,
        }
    }

    fn center(&self) -> Point {
        center(self.hitbox)
    }
}

/// The player while a scene moves them.
#[derive(Clone)]
struct Puppet {
    actor: Actor,
    /// Where the last pose put them. What moves them from there carries them.
    posed: (i32, i32),
    /// Where they are, if a scene puts them between pixels.
    between: Option<Point>,
    speed: Vec2,
    facing: Facing,
    animation: &'static str,
    play_requested: bool,
    /// The image to hold, if a scene picks it.
    frame: Option<PlayerFrame>,
    /// Walking somewhere, which turns friction off.
    walks: bool,
    /// Walks with their back to where they go.
    backwards: bool,
    falls: bool,
    slows: bool,
    /// Picks animations by itself.
    animates: bool,
    /// The camera follows.
    leads_camera: bool,
    active: bool,
    visible: bool,
    /// Only the dummy takes direction from the scene. The two arrivals
    /// run their own player scripts instead.
    state: State,
    on_ground: bool,
}

/// Which image of the player's animation to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerFrame {
    At(usize),
    Last,
}

impl Puppet {
    fn new(body: &Body) -> Puppet {
        // The original stands a ducking player up.
        let mut actor = Actor::new(standing(body.position));
        actor.remainder = body.remainder;
        Puppet {
            posed: (actor.rect.x + 4, actor.rect.bottom()),
            actor,
            between: None,
            speed: body.speed,
            facing: body.facing,
            animation: body.animation,
            play_requested: false,
            frame: None,
            walks: false,
            backwards: false,
            falls: true,
            slows: true,
            animates: true,
            leads_camera: false,
            active: true,
            visible: true,
            state: State::Dummy,
            on_ground: body.on_ground,
        }
    }

    /// Forgets what the scenes asked of the player, but for the friction.
    fn reset(&mut self) {
        self.state = State::Dummy;
        self.walks = false;
        self.falls = true;
        self.animates = true;
        self.frame = None;
    }

    fn body(&self) -> Body {
        let rect = self.actor.rect;
        Body {
            position: self.position(),
            hitbox: rect,
            // As tall as the hitbox less the two pixels at the feet.
            hurtbox: Rect::new(rect.x, rect.y, 8, 9),
            facing: self.facing,
            speed: self.speed,
            remainder: self.actor.remainder,
            on_ground: self.on_ground,
            animation: self.animation,
            holding: false,
            in_control: false,
            dead: false,
        }
    }

    fn position(&self) -> Point {
        let rect = self.actor.rect;
        self.between
            .unwrap_or(point((rect.x + 4) as f32, rect.bottom() as f32))
    }

    fn place(&mut self, at: Point) {
        self.actor.rect = standing(at);
        self.between = Some(at).filter(|at| *at != point(at.x.round(), at.y.round()));
    }

    /// A platform under the player moved them on their way.
    fn carry_to(&mut self, at: (i32, i32)) {
        let (x, y) = (at.0 - self.posed.0, at.1 - self.posed.1);
        self.actor.rect = self.actor.rect.offset(x, y);
        self.between = self.between.map(|at| shifted(at, x as f32, y as f32));
        self.posed = at;
    }

    fn pose(&mut self) -> Action {
        let rect = self.actor.rect;
        self.posed = (rect.x + 4, rect.bottom());
        let [x, y] = self.actor.remainder;
        Action::PosePlayer {
            pose: Pose {
                position: self.posed,
                speed: self.speed,
                facing: self.facing,
                animation: self.animation,
            },
            play: std::mem::take(&mut self.play_requested),
            state: self.state,
            remainder: vec2(x, y),
            on_ground: self.on_ground,
        }
    }

    fn play(&mut self, animation: &'static str) {
        self.animation = animation;
        self.play_requested = true;
    }

    /// Play once and leave the sprite to finish or loop on its own.
    fn act(&mut self, animation: &'static str) {
        self.animates = false;
        self.play(animation);
        self.frame = None;
    }

    fn steer(&mut self, gravity: f32, delta: f32) {
        if !self.on_ground && self.falls {
            self.speed.y = approach(self.speed.y, 160.0, 900.0 * gravity * delta);
        }
        if !self.walks {
            if self.speed.x.abs() > 90.0 {
                let limit = 90.0 * self.speed.x.signum();
                self.speed.x = approach(self.speed.x, limit, 2500.0 * delta);
            }
            if self.slows {
                self.speed.x = approach(self.speed.x, 0.0, 1000.0 * delta);
            }
        }
        if self.animates {
            self.play(match (self.on_ground, self.speed.x == 0.0) {
                (true, true) => "idle",
                (true, false) => "walk",
                (false, _) if self.speed.y < 0.0 => "jumpSlow",
                (false, _) => "fallSlow",
            });
        }
    }

    fn go(&mut self, world: &World, delta: f32) {
        if self.speed.x != 0.0 || self.speed.y != 0.0 {
            self.between = None;
        }
        let (x, y) = (self.speed.x * delta, self.speed.y * delta);
        if self.actor.move_by(world, Axis::X, x).is_some() {
            self.speed.x = 0.0;
        }
        if self.actor.move_by(world, Axis::Y, y).is_some() {
            self.speed.y = 0.0;
        }
    }
}

/// The standing player's hitbox, from the middle of the feet.
fn standing(at: Point) -> Rect {
    Rect::new(at.x.round() as i32 - 4, at.y.round() as i32 - 11, 8, 11)
}

fn center(rect: Rect) -> Point {
    point(
        rect.x as f32 + rect.width as f32 / 2.0,
        rect.y as f32 + rect.height as f32 / 2.0,
    )
}

/// Whether a circle and a box overlap.
fn touches(middle: Point, radius: f32, rect: Rect) -> bool {
    let nearest = point(
        middle.x.clamp(rect.x as f32, rect.right() as f32),
        middle.y.clamp(rect.y as f32, rect.bottom() as f32),
    );
    distance(middle, nearest) < radius
}

// ---------------------------------------------------------------------------
// The cast
// ---------------------------------------------------------------------------

/// What Badeline's sprite plays. The level draws it, so this counts the frames
/// of her steps alone, for their sound.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moves {
    /// An animation of the `badeline` sprite in `Sprites.xml`.
    pub animation: &'static str,
    /// Goes up whenever the animation starts over.
    pub starts: u32,
    /// The image to hold, if a scene picks it.
    pub frame: Option<usize>,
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
            self.frame = None;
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

/// Badeline where a scene places her.
#[derive(Clone)]
struct Double {
    facing: Facing,
    moves: Moves,
    /// How far to draw her from her place as she floats.
    float: Point,
    /// She swells for a moment when her mood changes.
    scale: f32,
    /// How far she floats at most, and which way.
    floatness: f32,
    float_way: Point,
    float_angle: f32,
    swell: Wiggle,
    /// Her sprite follows the mood that the textbox shows.
    has_moods: bool,
    /// What to go back to when the textbox shows no strong mood.
    mood_over: Option<&'static str>,
}

impl Double {
    fn new(facing: Facing) -> Double {
        Double {
            facing,
            moves: Moves {
                animation: "fallSlow",
                starts: 0,
                frame: None,
                timer: 0.0,
            },
            float: Point::default(),
            scale: 1.0,
            floatness: 2.0,
            float_way: point(0.0, 1.0),
            float_angle: 0.0,
            swell: Wiggle {
                seconds: 0.5,
                frequency: 4.0,
                time: 0.5,
            },
            has_moods: true,
            mood_over: None,
        }
    }

    /// Returns whether she takes a step.
    fn update(&mut self, mood: Option<&'static str>, delta: f32) -> bool {
        let steps = self.moves.update(delta);
        if let Some(mood) = mood.filter(|_| self.has_moods) {
            if self.mood_over.is_none() {
                self.mood_over = Some(self.moves.animation);
                if mood == "angry" {
                    self.swell.time = 0.0;
                }
            }
            self.moves.play(mood);
        } else if let Some(before) = self.mood_over.take() {
            if self.moves.animation == "angry" {
                self.swell.time = 0.0;
            }
            self.moves.play(before);
        }
        if let Some(swell) = self.swell.update(delta) {
            self.scale = 1.0 + 0.25 * swell;
        }
        self.float_angle += TAU * 0.25 * delta;
        let reach = self.float_angle.sin() * self.floatness;
        self.float = point(self.float_way.x * reach, self.float_way.y * reach);
        steps
    }
}

/// What her sprite does while she speaks in this way.
fn mood(speaker: &Portrait) -> Option<&'static str> {
    let is = |name: &Option<String>, wanted: &str| {
        name.as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case(wanted))
    };
    if !is(&speaker.sprite, "badeline") {
        return None;
    }
    if is(&speaker.animation, "scoff") {
        return Some("laugh");
    }
    let angry = ["yell", "freakA", "freakB", "freakC"];
    angry
        .iter()
        .any(|name| is(&speaker.animation, name))
        .then_some("angry")
}

/// Lets the player talk to whoever stands here.
#[derive(Clone)]
struct Talker {
    /// From the listener's feet.
    area: Rect,
    prompt: Point,
    /// The player must turn to the listener.
    must_face: bool,
    /// TalkComponent keeps PlayerOver briefly after disabling interaction.
    disabled_for: Option<f32>,
    hover_time: f32,
    cooldown: f32,
    is_near: bool,
}

impl Talker {
    /// Returns whether the player starts to talk to the listener at `at`.
    fn update(&mut self, at: Point, body: Body, on_ground: bool, talk: bool, delta: f32) -> bool {
        let area = self.area.offset(at.x as i32, at.y as i32);
        let away = at.x - body.position.x;
        self.is_near = self.disabled_for.is_none_or(|time| time < 0.05)
            && body.in_control
            && on_ground
            && body.hitbox.overlaps(area)
            && body.position.y < area.bottom() as f32 + 4.0
            && (!self.must_face || away.abs() <= 16.0 || body.facing.sign() == sign(away));
        if let Some(time) = &mut self.disabled_for {
            *time += delta;
        }
        if !self.is_near {
            self.hover_time = 0.0;
            return false;
        }
        self.hover_time += delta;
        let talks = talk && self.disabled_for.is_none() && self.cooldown <= 0.0;
        if talks {
            self.cooldown = 0.1;
        } else {
            self.cooldown -= delta;
        }
        talks
    }
}

/// The bird that waits for the player, to carry them off.
#[derive(Clone)]
struct Fling {
    sprite: Sprite,
    nodes: Vec<Point>,
    /// The second one, whose flight ends in a crash.
    crashes: bool,
    /// Has the player.
    started: bool,
    /// Keeps the player from walking past it.
    barrier: Option<Id>,
    /// Its way in.
    flight: Option<Key>,
    sheds: bool,
    is_silent: bool,
}

/// Badeline's orb, which throws the player up and goes on ahead.
#[derive(Clone)]
struct Boost {
    sprite: Sprite,
    /// Where it stops, itself first.
    nodes: Vec<Point>,
    node: usize,
    locks_camera: bool,
    can_skip: bool,
    is_last: bool,
    is_golden: bool,
    has_words: bool,
    travels: bool,
    collides: bool,
    holds: bool,
    shows_orb: bool,
    /// The orb leans towards the player.
    lean: Point,
    stretch: Option<Stretch>,
}

/// An orb on its way: `objects/badelineboost/stretch`, about its middle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stretch {
    pub scale: (f32, f32),
    pub rotation: f32,
}

/// A bolt, which grows down from its place.
#[derive(Clone)]
struct Strike {
    /// Each with its parent and width. Parents come first.
    nodes: Vec<(usize, Point, f32)>,
    random: crate::runtime::Random,
    height: f32,
    scale: f32,
    is_on: bool,
}

impl Strike {
    fn range(&mut self, from: i32, to: i32) -> f32 {
        (from + self.random.below((to - from) as usize) as i32) as f32
    }

    /// Grows from this node down to the full height.
    fn grow(&mut self, parent: usize, side: f32) {
        let from = self.nodes[parent].1;
        if from.y >= self.height {
            return;
        }
        let x = side * self.range(-8, 20);
        let y = self.range(8, 16);
        let width = (0.25 + (1.0 - (from.y + y) / self.height) * 0.75) * 10.0;
        self.nodes.push((parent, shifted(from, x, y), width));
        self.grow(self.nodes.len() - 1, side);
        let chance = f64::from(self.random.next()) * (1.0 / f64::from(i32::MAX));
        if (chance as f32) < 0.1 {
            self.nodes.push((parent, shifted(from, -x, y * 1.5), width));
            self.grow(self.nodes.len() - 1, -side);
        }
    }

    fn shake(&mut self) {
        for index in 0..self.nodes.len() {
            let x = self.range(-2, 2);
            self.nodes[index].1.x += x;
            if self.nodes[index].1.y != 0.0 {
                let y = self.range(-1, 1);
                self.nodes[index].1.y += y;
            }
        }
    }

    /// Lines from the strike's place, each with its width.
    fn lines(&self) -> Vec<(Point, Point, f32)> {
        let nodes = self.nodes.iter().skip(1);
        nodes
            .map(|&(parent, to, _)| {
                let (_, from, width) = self.nodes[parent];
                let width = width * self.scale;
                // Each line goes on for half its width.
                let past = distance(from, to).max(f32::MIN_POSITIVE);
                (from, lerp_point(from, to, 1.0 + width * 0.5 / past), width)
            })
            .collect()
    }
}

impl Boost {
    /// The first of `nodes` is where it starts.
    fn new(nodes: Vec<Point>) -> Boost {
        Boost {
            sprite: Sprite::new(&BOOST_IDLE),
            nodes,
            node: 0,
            locks_camera: false,
            can_skip: false,
            is_last: false,
            is_golden: false,
            has_words: false,
            travels: false,
            collides: true,
            holds: false,
            shows_orb: true,
            lean: Point::default(),
            stretch: None,
        }
    }
}

#[derive(Clone)]
struct Speech {
    textbox: Textbox,
    cues: &'static [Cue],
    /// The cue that runs now.
    cue: Option<Script>,
}

type Id = u32;
type Key = u32;
const PLAYER: Id = 0;

#[derive(Clone)]
enum Part {
    Player,
    /// Only runs scripts.
    Stagehand,
    Grave(Talker),
    Granny(Sprite, Option<Talker>),
    Double(Double),
    Bird {
        sprite: Sprite,
        is_silent: bool,
    },
    HubBird(Sprite),
    Fling(Fling),
    /// In the way once it has its solid.
    Barrier(Option<PlatformId>),
    Boost(Boost),
    Strike(Strike),
    Speech(Box<Speech>),
}

#[derive(Clone)]
struct Entity {
    depth: i32,
    /// Among those of its depth, the lower goes first.
    order: u32,
    position: Point,
    active: bool,
    visible: bool,
    part: Part,
    scripts: Vec<(Key, Script)>,
    /// Scripts with lower keys were dropped.
    first_key: Key,
    /// It joins at the start of the next tick.
    is_new: bool,
    /// It goes at the start of the next tick.
    is_leaving: bool,
    /// Runs as it joins.
    start: Once<Box<dyn FnOnce(&Shared)>>,
}

impl Entity {
    fn sprite(&mut self) -> Option<&mut Sprite> {
        match &mut self.part {
            Part::Granny(sprite, _) | Part::Bird { sprite, .. } | Part::HubBird(sprite) => {
                Some(sprite)
            }
            Part::Fling(fling) => Some(&mut fling.sprite),
            Part::Boost(boost) => Some(&mut boost.sprite),
            _ => None,
        }
    }
}

/// Someone or something to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct Figure {
    /// Lower is nearer. The player's is 0, or in front of everything if
    /// [`Farewell::player_in_front`].
    pub depth: i32,
    pub position: Point,
    pub look: Look,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Look {
    /// Draw her `float` from her position. She gives off a pale violet red
    /// light 8 pixels above her feet, which fades from 20 to 60.
    Badeline {
        moves: Moves,
        facing: Facing,
        scale: f32,
        float: Point,
    },
    /// Its origin is 16 and 24 pixels into the image. If it `shines`, it gives
    /// off a white light 8 pixels up, which fades from 8 to 32. Neither the
    /// hub's bird nor those that wait to carry the player do.
    Bird {
        image: Image,
        scale: (f32, f32),
        shines: bool,
    },
    /// Her origin is the middle of the image's bottom.
    Granny { image: Image, mirrored: bool },
    /// Centred on its position, but for the lean of the orb.
    Boost {
        orb: Option<(Image, Point)>,
        stretch: Option<Stretch>,
    },
    /// White lines from its position, each with its width.
    Lightning(Vec<(Point, Point, f32)>),
}

// ---------------------------------------------------------------------------
// The view
// ---------------------------------------------------------------------------

/// One colour over the whole screen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shade {
    pub opacity: f32,
    /// White, not black.
    pub white: bool,
}

/// Fades the screen in or out.
#[derive(Clone)]
struct Wipe {
    percent: f32,
    seconds: f32,
    /// To the dark, not from it.
    closes: bool,
    /// It first moves on the tick after it starts.
    is_new: bool,
    /// It waits a tick once it is through, then goes.
    is_through: bool,
    /// Where it leads.
    leads_to: Option<&'static str>,
}

/// The way to the moon. See [`Action::FadeSky`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ascent {
    /// Opacity of the black behind the player, at depth 8900.
    pub void: f32,
    /// The original's dark streaks fall past, at depth 20.
    pub has_streaks: bool,
    /// Opacity of the black in front of everything.
    pub dark: f32,
}

/// The last launch.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Launch {
    /// Opacity of the white behind everything, at depth 10010, and of the
    /// white and pink streaks that fall past, at depth 20.
    pub white: f32,
    pub has_streaks: bool,
    offset: Point,
    wave: Point,
    timer: f32,
    /// Where the bird is on the screen.
    bird: Point,
}

/// An image of the ending on the 1920x1080 screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layer {
    pub visible: bool,
    pub position: Point,
    pub origin: Point,
    pub scale: (f32, f32),
    pub opacity: f32,
}

impl Default for Layer {
    fn default() -> Layer {
        Layer {
            visible: false,
            position: Point::default(),
            origin: Point::default(),
            scale: (1.0, 1.0),
            opacity: 1.0,
        }
    }
}

/// The ending, from the atlas `Farewell`. Draw it over everything: black, the
/// frame on top of the one that the atlas links it to, `computer_dark`, the
/// four layers in order, the speedrun clock, and `shade`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EndScreen {
    /// None shows before the atlas is there.
    pub frame: Option<usize>,
    /// Zoom the frame about this point, which stays where it is.
    pub center: Point,
    pub zoom: f32,
    pub computer_dark: f32,
    /// `21-window`
    pub window: Layer,
    /// `21-picture`
    pub picture: Layer,
    /// `21-button`
    pub button: Layer,
    /// `21-cursor`
    pub cursor: Layer,
    pub shade: Shade,
    /// How far the speedrun clock has slid in, if the settings show one.
    pub clock: f32,
    shows_clock: bool,
}

const SCREEN_CENTER: Point = Point { x: 960.0, y: 540.0 };
const PICTURE_SCALE: f32 = 0.9;

impl EndScreen {
    fn new() -> EndScreen {
        EndScreen {
            frame: None,
            center: SCREEN_CENTER,
            zoom: 1.0,
            computer_dark: 0.0,
            window: Layer::default(),
            picture: Layer::default(),
            button: Layer::default(),
            cursor: Layer::default(),
            shade: Shade {
                opacity: 1.0,
                white: true,
            },
            clock: 0.0,
            shows_clock: false,
        }
    }
}

// ---------------------------------------------------------------------------
// The stage
// ---------------------------------------------------------------------------

/// The locks and the booster that the hub's scene hides at first.
#[derive(Clone)]
struct Hub {
    /// The trigger keeps reading the player's Y even after death.
    bright: Option<Rect>,
    /// Entity, world position and whether it shows, from the top down.
    locks: Vec<(i32, Point, bool)>,
    booster: Option<bool>,
}

#[derive(Clone)]
struct Stage {
    texts: Option<Rc<Texts>>,
    room: String,
    bounds: maps::Rect,
    space: bool,
    spawns: Vec<Point>,
    /// Where skipping the flight with the bird leaves the player.
    skip_node: Option<Point>,
    glitch: Option<(GlitchLength, bool, bool)>,
    hub: Hub,
    /// The map's bird, by its entity.
    map_bird: Option<(i32, Id)>,
    /// The session's music.
    music: Option<String>,

    input: Input,
    camera: Point,
    /// How low the orb lets the view go, once it was higher.
    camera_floor: f32,
    /// How long this tick is for all that `time_rate` slows down.
    delta: f32,
    time_rate: f32,
    world: World,

    entities: BTreeMap<Id, Entity>,
    /// What updates in this tick, in order.
    order: Vec<Id>,
    next_id: u32,
    /// The scripts that have not ended.
    running: HashSet<Key>,

    look: Body,
    puppet: Option<Puppet>,
    /// Which orb a free player has met in this tick's step. `None` until
    /// [`Farewell::touch`] has asked.
    met: Option<Option<Id>>,
    dashes: i32,
    max_dashes: i32,
    ignores_bounds: bool,

    // Who is in the scene, for its cues.
    scene: Option<(Cutscene, Id)>,
    badeline: Option<Id>,
    bird: Option<Id>,
    boost: Option<Id>,
    fling: Option<Id>,
    granny: Option<Id>,
    /// What a cue waits for, or stops.
    task: Option<Key>,

    cutscene: Option<Cutscene>,
    zoom: Zoom,
    wipe: Option<Wipe>,
    /// Wipes are white from now on.
    wipes_white: bool,
    /// What a scene fades over everything in the room.
    veil: Shade,
    ascent: Option<Ascent>,
    /// The player flew out, so leaving ends the black.
    ascended: bool,
    launch: Option<Launch>,
    end: Option<EndScreen>,
    snapshots: Vec<Snapshot>,
    /// As the last launch starts.
    has_golden: bool,
    /// The skip ends with this tick.
    is_skipped: bool,

    // What the scenes put back.
    /// Where the grave's orb appears.
    grave_orb: Point,
    /// Where the player was, or their spawn in the hub.
    origin: Point,
    moon_view: f32,
    /// Where the second bird waits after its scene.
    perch: Point,

    random: Random,
    /// Where the solids and the birds were as the tick began.
    solids: Vec<(PlatformId, Rect)>,
    birds: Vec<(Id, Point)>,
    /// The bird that went to a set place in this tick.
    placed_bird: Option<Id>,
    actions: Vec<Action>,
}

impl Stage {
    fn sound(&mut self, event: &'static str, position: Point) {
        self.actions.push(Action::Effect(Effect::Sound {
            event,
            position,
            parameters: Vec::new(),
        }));
    }

    fn body(&self) -> Body {
        self.puppet.as_ref().map_or(self.look, Puppet::body)
    }

    /// What the player has, and what they can have.
    /// The camera nears the player.
    fn follow(&mut self) {
        let target = self.camera_target();
        let amount = 1.0 - 0.01f32.powf(self.delta);
        self.move_camera(lerp_point(self.camera, target, amount));
    }

    /// Notes what platforms may carry, and from where.
    fn note_birds(&mut self) {
        let birds = self.entities.iter();
        let birds = birds.filter(|(_, it)| matches!(it.part, Part::Bird { .. }));
        self.birds = birds.map(|(&id, bird)| (id, bird.position)).collect();
        self.placed_bird = None;
        self.solids.clear();
        if !self.birds.is_empty() {
            let solids = self.world.platforms().iter();
            let solids = solids.filter(|it| it.kind == PlatformKind::Solid);
            self.solids.extend(solids.map(|it| (it.id, it.rect)));
        }
    }

    fn dash_counts(&self) -> (i32, i32) {
        (self.dashes, self.max_dashes)
    }

    fn corner(&self) -> Point {
        point(self.bounds.x as f32, self.bounds.y as f32)
    }

    fn bottom(&self) -> i32 {
        self.bounds.y + self.bounds.height
    }

    fn body_on_ground(&self) -> bool {
        let rect = self.body().hitbox;
        self.world.ground_below(rect, 1, true).is_some()
    }

    fn move_camera(&mut self, to: Point) {
        self.camera = to;
        self.actions.push(Action::MoveCamera(to));
    }

    /// The lowest view that the orb allows, and the highest.
    fn orb_limits(&self) -> Option<(f32, f32)> {
        let boost = self.entities.get(&self.boost?)?;
        let locks = matches!(&boost.part, Part::Boost(it) if it.locks_camera);
        let bottom = (self.bounds.y + self.bounds.height - 180) as f32;
        locks.then_some((self.camera_floor, (boost.position.y - 160.0).min(bottom)))
    }

    /// Where the camera belongs for the player.
    fn camera_target(&mut self) -> Point {
        let at = self.body().position;
        let offset = self.input.camera_offset;
        let clamp =
            |value: f32, start: i32, size: i32| (value).clamp(start as f32, (start + size) as f32);
        let room = self.bounds;
        let mut target = point(
            clamp(at.x - 160.0 + offset.x, room.x, room.width - 320),
            clamp(at.y - 90.0 + offset.y, room.y, room.height - 180),
        );
        self.camera_floor = self.camera_floor.min(self.camera.y + 180.0);
        if let Some((floor, ceiling)) = self.orb_limits() {
            target.y = target.y.min(floor).max(ceiling);
        }
        target
    }

    /// The spawn nearest the player.
    fn nearest_spawn(&self) -> Point {
        let to = self.body().position;
        let mut spawns = self.spawns.iter().copied();
        let first = spawns.next().unwrap_or(to);
        // Of two as near, the first.
        spawns.fold(first, |best, spawn| {
            if distance(spawn, to) < distance(best, to) {
                spawn
            } else {
                best
            }
        })
    }

    fn is_in_view(&self, at: Point) -> bool {
        let view = self.camera;
        at.x >= view.x - 32.0
            && at.y >= view.y - 32.0
            && at.x <= view.x + 352.0
            && at.y <= view.y + 212.0
    }

    /// Each lock appears as the view comes down to it.
    fn show_locks(&mut self) {
        let middle = self.camera.y + 90.0;
        for (index, (lock, center, shows)) in self.hub.locks.iter_mut().enumerate() {
            let top = center.y - 16.0;
            if !*shows && middle > top - 20.0 {
                *shows = true;
                self.actions.push(Action::StartSound {
                    voice: Voice::Lock(index as u8 + 1),
                    event: LOCKS_APPEAR[index],
                    at: *center,
                });
                self.actions.push(Action::AppearLock(*lock));
            }
        }
    }

    fn show_hub_at_once(&mut self) {
        for (_, _, shows) in &mut self.hub.locks {
            *shows = true;
        }
        if let Some(shows) = &mut self.hub.booster {
            *shows = true;
        }
    }

    /// Sounds what a sprite does at the image that it just came to.
    fn hear_sprite(&mut self, id: Id) {
        let Some(entity) = self.entities.get_mut(&id) else {
            return;
        };
        let (at, is_new) = (entity.position, entity.is_new);
        let Some(sprite) = entity.sprite() else {
            return;
        };
        if !std::mem::take(&mut sprite.changed) {
            return;
        }
        let (clip, frame) = (sprite.clip, sprite.frame);
        let plays = |wanted: &'static Clip| std::ptr::eq(clip, wanted);
        let is_silent = match &entity.part {
            Part::Bird { is_silent, .. } => *is_silent || is_new,
            Part::Fling(fling) => fling.is_silent,
            Part::Granny(..) => {
                if frame == 2 && plays(&GRANNY_WALK) && self.granny == Some(id) {
                    let away = distance(self.body().position, at);
                    self.actions.push(Action::FaintSound {
                        event: "event:/new_content/char/granny/cane_tap_ending",
                        at,
                        volume: 1.0 - part(away, 64.0, 128.0),
                    });
                } else if frame == 0 && plays(&GRANNY_LAUGH) {
                    self.sound("event:/char/granny/laugh_oneha", at);
                }
                return;
            }
            Part::HubBird(_) => false,
            _ => return,
        };
        let from = self.camera.x;
        if plays(&BIRD_PECK) && frame == 6 && at.x > from + 64.0 && at.x < from + 256.0 {
            self.sound("event:/game/general/bird_peck", at);
        }
        let flaps = plays(&BIRD_HOVER) || plays(&BIRD_STRUGGLE) || plays(&BIRD_FLY);
        if flaps && frame == 0 && !is_silent && self.is_in_view(at) {
            self.sound("event:/new_content/game/10_farewell/bird_wingflap", at);
        }
    }
}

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

    fn act(&self, action: Action) {
        self.get().actions.push(action);
    }

    fn sound(&self, event: &'static str, at: Point) {
        self.get().sound(event, at);
    }

    fn start_sound(&self, voice: Voice, event: &'static str, at: Point) {
        self.act(Action::StartSound { voice, event, at });
    }

    fn shake(&self, seconds: f32) {
        self.act(Action::Effect(Effect::Shake {
            direction: (0.0, 0.0),
            seconds,
        }));
    }

    fn shake_up(&self, seconds: f32) {
        self.act(Action::Effect(Effect::Shake {
            direction: (0.0, -1.0),
            seconds,
        }));
    }

    fn set_flag(&self, flag: &str, on: bool) {
        self.act(Action::SetFlag(flag.into(), on));
    }

    fn emit(&self, kind: Particle, count: u32, at: Point, spread: (f32, f32)) {
        self.act(Action::Particles {
            kind,
            count,
            at,
            spread: point(spread.0, spread.1),
        });
    }

    /// The small ring as Badeline or her orb comes or goes.
    fn ripple(&self, at: Point, seconds: f32) {
        self.act(Action::Burst {
            at,
            seconds,
            radius: (8.0, 32.0),
            strength: 0.5,
        });
    }

    /// The wide ring and the sparks as she vanishes.
    fn puff(&self, at: Point) {
        self.act(Action::Burst {
            at,
            seconds: 0.5,
            radius: (24.0, 96.0),
            strength: 0.4,
        });
        self.emit(Particle::Vanish, 12, at, (6.0, 6.0));
    }

    fn flash(&self, opacity: f32, player_in_front: bool) {
        self.act(Action::Flash {
            opacity,
            player_in_front,
        });
    }

    // Time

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

    /// Runs a tween of an entity. `step` gets how far it has come, up to 1.
    fn tween(&self, id: Id, seconds: f32, mut step: impl FnMut(&Shared, f32) + 'static) -> Key {
        let stage = self.clone();
        self.spawn(id, async move {
            let mut left = seconds;
            loop {
                left -= stage.delta();
                step(&stage, 1.0 - left.max(0.0) / seconds);
                if left <= 0.0 {
                    break;
                }
                frame().await;
            }
        })
    }

    /// Calls `then` once, after `seconds`.
    fn alarm(&self, id: Id, seconds: f32, then: impl FnOnce(&Shared) + 'static) {
        let stage = self.clone();
        self.spawn(id, async move {
            let mut left = seconds - stage.delta();
            while left > 0.0 {
                frame().await;
                left -= stage.delta();
            }
            then(&stage);
        });
    }

    /// Whether the clock passes a multiple of `interval` in this tick.
    fn on_interval(&self, interval: f32) -> bool {
        let stage = self.get();
        calc::scene_interval(stage.input.clock, stage.delta, interval)
    }

    // Entities and their scripts

    /// An entity that joins at the start of the next tick.
    fn add(&self, depth: i32, position: Point, part: Part) -> Id {
        let mut stage = self.get();
        let id = stage.next_id;
        stage.next_id += 1;
        let entity = Entity {
            depth,
            order: id,
            position,
            active: true,
            visible: true,
            part,
            scripts: Vec::new(),
            first_key: 0,
            is_new: true,
            is_leaving: false,
            start: Once(None),
        };
        stage.entities.insert(id, entity);
        id
    }

    /// An entity goes at the start of the next tick. Until then it acts.
    fn remove(&self, id: Id) {
        self.entity(id, |entity| entity.is_leaving = true);
    }

    /// Harmless if the entity is gone.
    fn entity(&self, id: Id, change: impl FnOnce(&mut Entity)) {
        if let Some(entity) = self.get().entities.get_mut(&id) {
            change(entity);
        }
    }

    fn set_depth(&self, id: Id, depth: i32) {
        let mut stage = self.get();
        // The last to come to a depth is the last to update there.
        let order = stage.next_id;
        stage.next_id += 1;
        if let Some(entity) = stage.entities.get_mut(&id) {
            (entity.depth, entity.order) = (depth, order);
        }
    }

    fn scene_id(&self) -> Id {
        self.get().scene.expect("a scene runs").1
    }

    fn at(&self, id: Id) -> Point {
        let stage = self.get();
        let entity = stage.entities.get(&id);
        entity.expect("scripts keep who they need").position
    }

    fn place(&self, id: Id, at: Point) {
        self.entity(id, |entity| entity.position = at);
    }

    fn play(&self, id: Id, clip: &'static Clip) {
        self.sprite(id, |sprite| sprite.play(clip));
        self.get().hear_sprite(id);
    }

    fn sprite(&self, id: Id, change: impl FnOnce(&mut Sprite)) {
        self.entity(id, |entity| {
            if let Some(sprite) = entity.sprite() {
                change(sprite);
            }
        });
    }

    fn double(&self, id: Id, change: impl FnOnce(&mut Double)) {
        self.entity(id, |entity| {
            if let Part::Double(double) = &mut entity.part {
                change(double);
            }
        });
    }

    fn fling(&self, id: Id, change: impl FnOnce(&mut Fling)) {
        self.entity(id, |entity| {
            if let Part::Fling(fling) = &mut entity.part {
                change(fling);
            }
        });
    }

    fn boost(&self, id: Id, change: impl FnOnce(&mut Boost)) {
        self.entity(id, |entity| {
            if let Part::Boost(boost) = &mut entity.part {
                change(boost);
            }
        });
    }

    fn strike(&self, id: Id, change: impl FnOnce(&mut Strike)) {
        self.entity(id, |entity| {
            if let Part::Strike(strike) = &mut entity.part {
                change(strike);
            }
        });
    }

    /// Gives an entity a script. It first runs when the entity next updates,
    /// which may still be in this tick.
    fn spawn(&self, id: Id, script: impl Future<Output = ()> + 'static) -> Key {
        let mut stage = self.get();
        let key = stage.next_id;
        stage.next_id += 1;
        if let Some(entity) = stage.entities.get_mut(&id) {
            entity.scripts.push((key, Box::pin(script)));
            stage.running.insert(key);
        }
        key
    }

    fn stop(&self, script: Key) {
        self.get().running.remove(&script);
    }

    fn drop_scripts(&self, id: Id) {
        let mut stage = self.get();
        let next = stage.next_id;
        if let Some(entity) = stage.entities.get_mut(&id) {
            entity.first_key = next;
        }
    }

    async fn ended(&self, script: Option<Key>) {
        while script.is_some_and(|key| self.get().running.contains(&key)) {
            frame().await;
        }
    }

    fn run_scripts(&self, id: Id) {
        let mut scripts = Vec::new();
        self.entity(id, |entity| scripts = std::mem::take(&mut entity.scripts));
        let goes_on = |key: Key| {
            let stage = self.get();
            let entity = stage.entities.get(&id);
            stage.running.contains(&key) && entity.is_some_and(|it| key >= it.first_key)
        };
        scripts.retain_mut(|(key, script)| {
            if goes_on(*key) && resume(script) {
                self.stop(*key);
            }
            goes_on(*key)
        });
        // Those that joined meanwhile come last.
        self.entity(id, |entity| {
            scripts.append(&mut entity.scripts);
            entity.scripts = scripts;
        });
    }

    // The player

    fn body(&self) -> Body {
        self.get().body()
    }

    fn feet(&self) -> Point {
        self.body().position
    }

    fn on_ground(&self) -> bool {
        self.get().body_on_ground()
    }

    fn nearest_spawn(&self) -> Point {
        self.get().nearest_spawn()
    }

    /// Runs `change` on the puppet, taking over the player if need be.
    fn puppet<T>(&self, change: impl FnOnce(&mut Puppet) -> T) -> T {
        let mut stage = self.get();
        let body = stage.look;
        change(stage.puppet.get_or_insert_with(|| Puppet::new(&body)))
    }

    /// Hands the player back, as they are now.
    fn release(&self) {
        let mut stage = self.get();
        if let Some(mut puppet) = stage.puppet.take() {
            stage.look = Body {
                in_control: true,
                ..puppet.body()
            };
            stage.actions.push(puppet.pose());
            stage.actions.push(Action::FreePlayer);
        }
    }

    fn face(&self, facing: Facing) {
        self.puppet(|puppet| puppet.facing = facing);
    }

    fn set_dashes(&self, dashes: i32) {
        let mut stage = self.get();
        stage.dashes = dashes;
        stage.actions.push(Action::SetDashes(dashes));
    }

    fn set_max_dashes(&self, dashes: i32) {
        let mut stage = self.get();
        stage.max_dashes = dashes;
        stage.actions.push(Action::SetMaxDashes(dashes));
    }

    /// Moves the player down by `step` at a time while `goes_on`.
    fn drop_player(&self, step: i32, goes_on: impl Fn(&Stage) -> bool) {
        // No room is taller than this many steps.
        for _ in 0..4000 {
            let stage = &mut *self.get();
            if stage.body_on_ground() || !goes_on(stage) {
                break;
            }
            if let Some(puppet) = &mut stage.puppet {
                puppet.actor.move_exact(&stage.world, Axis::Y, step);
            }
        }
    }

    /// Drops the player to the ground, or out of the room.
    fn drop_in_room(&self) {
        let bottom = self.get().bottom();
        self.drop_player(16, |stage| stage.body().hitbox.bottom() < bottom);
    }

    /// Walks to within four pixels of `x`, or to a wall.
    async fn walk_to(&self, x: f32, backwards: bool) {
        let offset = move || x - self.feet().x;
        self.puppet(|_| ());
        if offset().abs() <= 4.0 {
            return;
        }
        self.start_walking(sign(offset()), backwards);
        while offset().abs() > 4.0 && !self.meets_wall(sign(offset())) {
            self.speed_up(offset(), 1.0);
            frame().await;
        }
        self.stop_walking();
    }

    /// Walks to `x` itself, or to a wall.
    async fn walk_to_exactly(&self, x: i32, backwards: bool, pace: f32) {
        let offset = move || x as f32 - self.feet().x;
        self.puppet(|_| ());
        let side = sign(offset());
        if side == 0 {
            return;
        }
        self.start_walking(side, backwards);
        // Backwards, only a wall in front of them would stop them.
        let front = if backwards { -side } else { side };
        while offset() != 0.0 && !self.meets_wall(front) {
            self.speed_up(offset(), pace);
            if sign(offset()) != side {
                let y = self.feet().y;
                self.puppet(|puppet| puppet.place(point(x as f32, y)));
                break;
            }
            frame().await;
        }
        self.puppet(|puppet| puppet.speed.x = 0.0);
        self.stop_walking();
    }

    fn start_walking(&self, side: i32, backwards: bool) {
        self.puppet(|puppet| {
            puppet.walks = true;
            puppet.backwards = backwards;
            puppet.facing = facing(if backwards { -side } else { side });
        });
    }

    fn stop_walking(&self) {
        self.puppet(|puppet| {
            puppet.walks = false;
            puppet.backwards = false;
            puppet.play("idle");
        });
    }

    fn meets_wall(&self, side: i32) -> bool {
        let stage = self.get();
        let beside = stage.body().hitbox.offset(side, 0);
        stage.world.solid_at(beside).is_some()
    }

    fn speed_up(&self, offset: f32, pace: f32) {
        let target = sign(offset) as f32 * WALK_SPEED * pace;
        let step = 1000.0 * self.delta();
        self.puppet(|puppet| puppet.speed.x = approach(puppet.speed.x, target, step));
    }

    /// Flies up into the room from below and sinks to the ground at `spawn`.
    async fn land_from_below(&self, spawn: Point) {
        self.set_depth(PLAYER, TOP);
        self.puppet(|puppet| {
            puppet.speed = Vec2::ZERO;
            puppet.visible = true;
            puppet.play("jumpSlow");
        });
        while self.feet().y > spawn.y - 8.0 {
            {
                let stage = &mut *self.get();
                let rise = -200.0 * stage.delta;
                if let Some(puppet) = &mut stage.puppet {
                    puppet.actor.move_by(&stage.world, Axis::Y, rise);
                }
            }
            frame().await;
        }
        self.puppet(|puppet| puppet.speed.y = -200.0);
        while self.body().speed.y < 0.0 {
            let delta = self.delta();
            self.puppet(|puppet| puppet.speed.y += delta * 400.0);
            frame().await;
        }
        self.puppet(|puppet| puppet.speed.y = 0.0);
        self.wait(0.2).await;
        self.puppet(|puppet| puppet.play("fallSlow"));
        let mut gravity = 100.0;
        while !self.on_ground() {
            let delta = self.delta();
            self.puppet(|puppet| puppet.speed.y += delta * gravity);
            gravity = approach(gravity, 2.0, delta * 50.0);
            frame().await;
        }
        self.set_depth(PLAYER, 0);
    }

    // Badeline

    fn bring_double(&self, at: Point, facing: Facing) -> Id {
        let id = self.add(0, at, Part::Double(Double::new(facing)));
        self.get().badeline = Some(id);
        id
    }

    fn vanish(&self) {
        let gone = self.get().badeline.take();
        if let Some(id) = gone {
            let at = self.at(id);
            self.sound("event:/char/badeline/disappear", at);
            self.puff(shifted(at, 0.0, -4.0));
            self.remove(id);
        }
    }

    fn drop_double(&self) {
        let gone = self.get().badeline.take();
        if let Some(id) = gone {
            self.remove(id);
        }
    }

    /// The one who talks now.
    fn her(&self) -> Id {
        let her = self.get().badeline;
        her.expect("Badeline is in the scene")
    }

    /// She floats to `target`. Then she steadies, unless `at_once`.
    async fn float_to(
        &self,
        id: Id,
        target: Point,
        faces: bool,
        turns: Option<Facing>,
        at_once: bool,
    ) {
        let from = self.at(id);
        self.double(id, |her| {
            her.moves.play("fallSlow");
            if faces && target.x != from.x {
                her.facing = facing(sign(target.x - from.x));
            }
        });
        let away = distance(from, target).max(f32::MIN_POSITIVE);
        let across = point(-(target.y - from.y) / away, (target.x - from.x) / away);
        let mut speed = 0.0;
        while self.at(id) != target {
            let delta = self.delta();
            speed = approach(speed, 120.0, 240.0 * delta);
            self.place(id, approach_point(self.at(id), target, speed * delta));
            self.double(id, |her| {
                her.floatness = approach(her.floatness, 4.0, 8.0 * delta);
                her.float_way = approach_point(her.float_way, across, delta * 12.0);
            });
            frame().await;
        }
        let mut floatness = 0.0;
        self.double(id, |her| {
            if at_once {
                her.floatness = 2.0;
            }
            floatness = her.floatness;
        });
        while floatness != 2.0 {
            floatness = approach(floatness, 2.0, 8.0 * self.delta());
            self.double(id, |her| her.floatness = floatness);
            frame().await;
        }
        if let Some(facing) = turns {
            self.double(id, |her| her.facing = facing);
        }
    }

    async fn walk_double_to(&self, id: Id, x: f32, speed: f32) {
        let from = self.at(id);
        self.double(id, |her| {
            her.floatness = 0.0;
            her.moves.play("walk");
            if x != from.x {
                her.facing = facing(sign(x - from.x));
            }
        });
        while self.at(id).x != x {
            let next = approach(self.at(id).x, x, self.delta() * speed);
            self.place(id, point(next, from.y));
            frame().await;
        }
        self.double(id, |her| her.moves.play("idle"));
    }

    // The bird

    fn bring_bird(&self, at: Point, clip: &'static Clip, side: f32) -> Id {
        let mut sprite = Sprite::new(clip);
        sprite.scale.0 = side;
        let part = Part::Bird {
            sprite,
            is_silent: false,
        };
        let id = self.add(0, at, part);
        self.get().bird = Some(id);
        id
    }

    fn drop_bird(&self) {
        let gone = self.get().bird.take();
        if let Some(id) = gone {
            self.remove(id);
        }
    }

    fn turn_bird(&self, id: Id, side: f32) {
        self.sprite(id, |sprite| sprite.scale.0 = side);
    }

    fn bird_side(&self, id: Id) -> f32 {
        let mut side = 1.0;
        self.sprite(id, |sprite| side = sprite.scale.0);
        side
    }

    async fn caw(&self, id: Id) {
        self.play(id, &BIRD_CROAK);
        let croaks = || {
            let mut frame = 0;
            self.sprite(id, |sprite| frame = sprite.frame);
            frame < 9
        };
        while croaks() {
            frame().await;
        }
        self.sound("event:/game/general/bird_squawk", self.at(id));
    }

    /// The bird jumps away from where it looks, this many times as far.
    async fn startle(&self, id: Id, event: Option<&'static str>, seconds: f32, reach: (f32, f32)) {
        if let Some(event) = event {
            self.sound(event, self.at(id));
        }
        self.emit(Particle::Dust, 8, self.at(id), (4.0, 0.0));
        self.play(id, &BIRD_JUMP);
        let jump = self.tween(id, seconds, move |stage, progress| {
            let eased = cube_out(progress);
            let at = stage.at(id);
            if eased < 0.5 && stage.on_interval(0.05) {
                stage.emit(Particle::Feather, 2, shifted(at, 0.0, -6.0), (4.0, 4.0));
            }
            let speed = lerp(100.0, 20.0, eased) * stage.delta();
            let away = -stage.bird_side(id);
            stage.place(id, shifted(at, away * speed * reach.0, -speed * reach.1));
        });
        self.ended(Some(jump)).await;
    }

    /// The bird turns round and flies out at the top.
    async fn fly_away(&self, id: Id, climb: f32) {
        self.play(id, &BIRD_FLY);
        let side = -self.bird_side(id);
        self.turn_bird(id, side);
        self.fly_out(
            id,
            (side * 20.0, -40.0 * climb),
            (side * 140.0, -120.0 * climb),
            0,
        )
        .await;
    }

    /// Speeds up until it is `above` pixels out of the room, then goes.
    async fn fly_out(&self, id: Id, mut speed: (f32, f32), pull: (f32, f32), above: i32) {
        let top = (self.get().bounds.y - above) as f32;
        while self.at(id).y > top {
            let delta = self.delta();
            speed.0 += pull.0 * delta;
            speed.1 += pull.1 * delta;
            self.place(id, shifted(self.at(id), speed.0 * delta, speed.1 * delta));
            frame().await;
        }
        self.remove(id);
    }

    async fn startle_and_fly_away(&self, id: Id) {
        self.set_depth(id, TOP);
        let flag = format!("bird_fly_away_{}", self.get().room);
        self.set_flag(&flag, true);
        let event = Some("event:/game/general/bird_startle");
        nested(self.startle(id, event, 0.8, (1.0, 1.0))).await;
        nested(self.fly_away(id, 1.0)).await;
    }

    /// Puts the bird here, whatever carries it.
    fn place_bird(&self, id: Id, at: Point) {
        self.place(id, at);
        self.get().placed_bird = Some(id);
    }

    async fn fly_to(&self, id: Id, target: Point, slowness: f32, is_heard: bool) {
        self.play(id, &BIRD_FLY);
        let from = self.at(id);
        if is_heard {
            let event = "event:/new_content/game/10_farewell/bird_relocate";
            self.start_sound(Voice::Bird, event, from);
        }
        if target.x != from.x {
            self.turn_bird(id, sign(target.x - from.x) as f32);
        }
        let control = shifted(lerp_point(from, target, 0.75), 0.0, -30.0);
        let seconds = distance(from, target) / 100.0 * slowness;
        let (mut progress, mut at) = (0.0, from);
        while progress < 0.95 {
            at = floor(curve(from, target, control, sine_in_out(progress)));
            self.place_bird(id, at);
            self.sprite(id, |sprite| sprite.rate = 1.0 - progress * 0.5);
            frame().await;
            progress += self.delta() / seconds;
        }
        // The bird may be gone by now, but not its dust.
        self.emit(Particle::Dust, 8, at, (4.0, 0.0));
        self.place_bird(id, target);
        self.turn_bird(id, -1.0);
        self.sprite(id, |sprite| sprite.rate = 1.0);
        self.play(id, &BIRD_IDLE);
    }

    // Lightning

    fn strike_down(&self, at: Point, seed: i32, height: f32, delay: f32) {
        let part = Part::Strike(Strike {
            nodes: Vec::new(),
            random: crate::runtime::Random::new(seed),
            height,
            scale: 1.0,
            is_on: false,
        });
        let id = self.add(BEHIND_ALL, at, part);
        let stage = self.clone();
        self.spawn(id, async move {
            if delay > 0.0 {
                stage.wait(delay).await;
            }
            stage.strike(id, |strike| {
                strike.nodes.push((0, Point::default(), 10.0));
                strike.grow(0, -1.0);
            });
            for blink in 0..5 {
                stage.strike(id, |strike| strike.is_on = true);
                stage.wait((1.0 - blink as f32 / 5.0) * 0.1).await;
                stage.strike(id, |strike| {
                    strike.scale -= 0.2;
                    strike.is_on = false;
                    strike.shake();
                });
                stage.wait(0.01).await;
            }
            stage.remove(id);
        });
    }

    // The view

    fn camera(&self) -> Point {
        self.get().camera
    }

    fn move_camera(&self, to: Point) {
        self.get().move_camera(to);
    }

    /// Eases the camera from where it is.
    async fn camera_to(&self, to: Point, seconds: f32, ease: fn(f32) -> f32) {
        let from = self.camera();
        let step = |progress| self.move_camera(lerp_point(from, to, ease(progress)));
        self.over(seconds, step).await;
        self.move_camera(to);
    }

    /// The focus jumps, which does not show while nothing is zoomed.
    async fn zoom_to(&self, focus: Point, factor: f32, seconds: f32) {
        self.get().zoom.focus = focus;
        self.ease_zoom(factor, seconds).await;
    }

    async fn zoom_back(&self, seconds: f32) {
        self.ease_zoom(1.0, seconds).await;
        self.reset_zoom();
    }

    async fn ease_zoom(&self, to: f32, seconds: f32) {
        let from = self.get().zoom.factor;
        let step = |progress| self.get().zoom.factor = lerp(from, to, sine_in_out(progress));
        self.over(seconds, step).await;
        self.get().zoom.factor = to;
    }

    fn reset_zoom(&self) {
        self.get().zoom = Zoom::default();
    }

    fn start_wipe(&self, seconds: f32, closes: bool) {
        self.get().wipe = Some(Wipe {
            percent: 0.0,
            seconds,
            closes,
            is_new: true,
            is_through: false,
            leads_to: None,
        });
    }

    async fn wiped(&self) {
        while self.get().wipe.as_ref().is_some_and(|it| it.percent < 1.0) {
            frame().await;
        }
    }

    fn teleport(&self, room: &'static str, arrival: Arrival) {
        self.act(Action::Teleport { room, arrival });
    }

    // Words

    fn open_line(&self, line: Line, cues: &'static [Cue]) -> Id {
        let speech = Speech {
            textbox: Textbox::new(self.get().line(line)),
            cues,
            cue: None,
        };
        self.add(0, Point::default(), Part::Speech(Box::new(speech)))
    }

    /// `yield return Textbox.Say(...)`: shows a text, and runs `cues` at its
    /// triggers.
    async fn say(&self, line: Line, cues: &'static [Cue]) {
        nested(async {
            let id = self.open_line(line, cues);
            let talks = || {
                let stage = self.get();
                let part = stage.entities.get(&id).map(|entity| &entity.part);
                matches!(part, Some(Part::Speech(speech)) if speech.textbox.is_open())
            };
            while talks() {
                frame().await;
            }
        })
        .await;
    }
}

// ---------------------------------------------------------------------------
// Scenes: how each starts and ends
// ---------------------------------------------------------------------------

impl Shared {
    /// Adds a scene. It starts as it joins, at the start of the next tick:
    /// first `on_start`, then `script` as the scene's entity updates.
    fn begin_scene<S: Future<Output = ()> + 'static>(
        &self,
        cutscene: Cutscene,
        depth: i32,
        on_start: impl FnOnce(&Shared) + 'static,
        script: impl FnOnce(Shared, Id) -> S + 'static,
    ) {
        let id = self.add(depth, Point::default(), Part::Stagehand);
        self.on_join(id, move |stage| {
            stage.enter_scene(cutscene, id);
            on_start(stage);
            stage.spawn(id, script(stage.clone(), id));
        });
    }

    fn on_join(&self, id: Id, start: impl FnOnce(&Shared) + 'static) {
        self.entity(id, |entity| entity.start = Once(Some(Box::new(start))));
    }

    fn enter_scene(&self, cutscene: Cutscene, id: Id) {
        let mut stage = self.get();
        stage.cutscene = Some(cutscene);
        stage.scene = Some((cutscene, id));
    }

    /// Puts everything where the running scene leaves it, whether it played
    /// out or the player skipped it.
    fn end_scene(&self, skipped: bool) {
        let scene = self.get().scene.take();
        let Some((cutscene, id)) = scene else {
            return;
        };
        match cutscene {
            Cutscene::DebugMode => end_debug_talk(self, id),
            Cutscene::Grave => end_grave(self),
            Cutscene::FlyToMoon => end_flight_to_moon(self),
            Cutscene::Moon => end_moon(self),
            Cutscene::Hub => end_hub(self, skipped),
            Cutscene::MissBird => end_missed_bird(self, skipped),
            Cutscene::CatchBird => end_caught_bird(self, skipped),
            Cutscene::BadelineHelps => end_help(self, skipped),
            Cutscene::LastRoom { first } => end_last_room(self, first, skipped),
            Cutscene::LastLaunch => end_last_launch(self, skipped),
            Cutscene::Farewell => end_farewell(self, skipped),
            Cutscene::Ending => end_ending(self, id),
        }
        if !skipped {
            // A skip only ends once the screen is open again.
            self.get().cutscene = None;
        }
        // Granny, and the ending's last image, outlive their scenes.
        if !matches!(cutscene, Cutscene::DebugMode | Cutscene::Ending) {
            self.remove(id);
        }
    }

    fn set_snapshot(&self, snapshot: Snapshot, on: bool) {
        let mut stage = self.get();
        if stage.snapshots.contains(&snapshot) != on {
            if on {
                stage.snapshots.push(snapshot);
            } else {
                stage.snapshots.retain(|it| *it != snapshot);
            }
            stage.actions.push(Action::SetSnapshot(snapshot, on));
        }
    }

    fn set_music(&self, music: &'static str, ambience: Option<&'static str>) {
        let mut stage = self.get();
        stage.music = Some(music.into());
        stage.actions.push(Action::SetMusic { music, ambience });
    }
}

async fn skip(stage: Shared) {
    // The original decides this as the scene starts.
    let opens = !matches!(
        stage.get().cutscene,
        Some(Cutscene::LastLaunch | Cutscene::Farewell | Cutscene::Ending)
    );
    stage.start_wipe(0.25, true);
    nested(stage.wiped()).await;
    stage.end_scene(true);
    stage.reset_zoom();
    if opens {
        stage.start_wipe(0.25, false);
        // This one moves at once.
        if let Some(wipe) = &mut stage.get().wipe {
            wipe.is_new = false;
        }
        nested(stage.wiped()).await;
    }
}

// The grave

async fn visit_grave(stage: Shared, grave: Point, orb: Point) {
    stage.puppet(|player| {
        player.leads_camera = true;
        player.falls = false;
        player.speed.y = 0.0;
    });
    stage.wait(0.1).await;
    nested(stage.walk_to_exactly(grave.x as i32 - 30, false, 1.0)).await;
    stage.wait(0.1).await;
    stage.face(Facing::Right);
    stage.wait(0.2).await;
    nested(stage.zoom_to(point(160.0, 90.0), 2.0, 3.0)).await;
    stage.puppet(|player| player.leads_camera = false);
    stage.wait(0.5).await;
    let cues = &[Cue::StepToGrave, Cue::GraveBadeline, Cue::SitAtGrave];
    stage.say(Line::Grave, cues).await;
    stage.wait(1.0).await;
    nested(watch_bird(&stage, grave)).await;
    nested(rejoin(&stage)).await;
    stage.wait(0.1).await;
    nested(stage.zoom_back(0.5)).await;
    stage.wait(0.3).await;
    stage.ripple(orb, 0.5);
    stage.sound(ORB_APPEARS, orb);
    stage.add_orb(orb);
    stage.wait(0.2).await;
    stage.end_scene(false);
}

const ORB_APPEARS: &str = "event:/new_content/char/badeline/booster_first_appear";

/// A bird lands on the grave, and flies off as the player gets up.
async fn watch_bird(stage: &Shared, grave: Point) {
    let from = shifted(stage.feet(), 88.0, -200.0);
    let bird = stage.bring_bird(from, &BIRD_FALL, -1.0);
    stage.entity(bird, |entity| {
        if let Part::Bird { is_silent, .. } = &mut entity.part {
            *is_silent = true;
        }
    });
    stage.start_sound(Voice::Bird, "event:/game/general/bird_in", from);
    let to = shifted(grave, 1.0, -16.0);
    stage
        .over(2.0, |progress| {
            let at = lerp_point(from, to, quad_out(progress));
            stage.place(bird, at);
            stage.act(Action::MoveSound {
                voice: Voice::Bird,
                at,
            });
            if progress > 0.5 {
                stage.play(bird, &BIRD_FLY);
            }
        })
        .await;
    stage.place(bird, to);
    stage.play(bird, &BIRD_IDLE);
    stage.wait(0.5).await;
    stage.play(bird, &BIRD_CROAK);
    stage.wait(0.6).await;
    stage.sound("event:/game/general/bird_squawk", to);
    stage.wait(0.9).await;
    stage.sound("event:/char/madeline/stand", stage.feet());
    stage.puppet(|player| player.play("idle"));
    stage.wait(1.0).await;
    nested(stage.startle_and_fly_away(bird)).await;
}

async fn rejoin(stage: &Shared) {
    let her = stage.her();
    let from = stage.at(her);
    stage.sound("event:/new_content/char/badeline/maddy_join_quick", from);
    stage
        .over(0.25, |progress| {
            stage.place(her, lerp_point(from, stage.feet(), cube_in(progress)));
        })
        .await;
    stage.ripple(stage.body().center(), 0.5);
    stage.set_max_dashes(2);
    stage.set_dashes(2);
    stage.remove(her);
}

fn end_grave(stage: &Shared) {
    stage.face(Facing::Right);
    stage.release();
    stage.set_max_dashes(2);
    stage.set_dashes(2);
    stage.drop_double();
    stage.drop_bird();
    if stage.get().boost.is_none() {
        let orb = stage.get().grave_orb;
        stage.add_orb(orb);
    }
    stage.reset_zoom();
}

// The flight to the moon

/// Lifts the player off once they are as high as `line`, and out at the top
/// after the scene.
async fn ascend(stage: Shared, id: Id) {
    let line = stage.at(id).y;
    while stage.feet().y > line {
        frame().await;
    }
    stage.wait(1.6).await;
    stage.get().ascent = Some(Ascent {
        has_streaks: true,
        ..Ascent::default()
    });
    stage.set_flag("beginswap_9", true);
    stage.puppet(|player| {
        player.act("launch");
        player.speed = Vec2::ZERO;
        player.falls = false;
    });
    stage.act(Action::PlayAmbience(Some(
        "event:/new_content/env/10_rushingvoid",
    )));
    nested(fade_sky(&stage)).await;
    stage.wait(0.25).await;
    stage.begin_scene(
        Cutscene::FlyToMoon,
        0,
        |_| (),
        |stage, id| async move {
            fly_to_moon(&stage, id).await;
        },
    );
    frame().await;
    while stage.get().cutscene.is_some() {
        frame().await;
    }
    stage.act(Action::AllowRetry(false));
    stage.puppet(|player| player.act("launch"));
    stage.sound("event:/char/madeline/summit_flytonext", stage.feet());
    stage.wait(0.25).await;
    let from = stage.feet();
    stage
        .over(1.0, |progress| {
            let shake = stage.get().random.shake();
            let at = shifted(from, 0.0, 60.0 * cube_in_out(progress));
            stage.puppet(|player| player.place(shifted(at, shake.x, shake.y)));
        })
        .await;
    let from = stage.feet();
    stage
        .over(0.5, |progress| {
            let before = stage.feet().y;
            let at = shifted(from, 0.0, -160.0 * sine_in(progress));
            stage.puppet(|player| player.place(at));
            if progress == 0.0 || passed(at.y, before, 16.0) {
                stage.act(Action::SpeedRing(stage.body().center()));
            }
            if let Some(ascent) = &mut stage.get().ascent {
                ascent.dark = (progress - 0.5).max(0.0) * 2.0;
            }
        })
        .await;
    stage.act(Action::AllowRetry(true));
    stage.get().ascended = true;
    let top = stage.get().bounds.y as f32;
    let at_x = stage.feet().x;
    stage.puppet(|player| player.place(point(at_x, top)));
    stage.release();
    stage.act(Action::SummitLaunch { at_x });
    stage.set_flag("bgswap_9", true);
    stage.act(Action::SetTransitionSeconds(0.05));
}

async fn fade_sky(stage: &Shared) {
    let mut fade = 0.0;
    loop {
        fade = approach(fade, 1.0, stage.delta() / 2.0);
        stage.act(Action::FadeSky(fade));
        if let Some(ascent) = &mut stage.get().ascent {
            ascent.void = fade;
        }
        if fade == 1.0 {
            break;
        }
        frame().await;
    }
}

/// The player and Badeline circle each other as they talk.
async fn fly_to_moon(stage: &Shared, id: Id) {
    let origin = stage.feet();
    stage.get().origin = origin;
    let part = |stage: &Shared| {
        stage.emit(Particle::Split, 16, stage.body().center(), (6.0, 6.0));
        stage.act(Action::Burst {
            at: stage.feet(),
            seconds: 0.4,
            radius: (8.0, 32.0),
            strength: 0.5,
        });
    };
    stage.sound("event:/char/badeline/maddy_split", Point::default());
    part(stage);
    stage.set_dashes(1);
    stage.face(Facing::Right);
    let her = stage.bring_double(origin, Facing::Left);
    stage.double(her, |her| her.has_moods = false);
    let spins = Rc::new(Cell::new(true));
    stage.spawn(id, spin(stage.clone(), her, spins.clone()));
    stage.say(Line::FlyToMoon, &[]).await;
    stage.sound("event:/char/badeline/maddy_join", Point::default());
    spins.set(false);
    stage.wait(0.25).await;
    stage.remove(her);
    stage.set_dashes(2);
    part(stage);
    stage.end_scene(false);
}

async fn spin(stage: Shared, her: Id, spins: Rc<Cell<bool>>) {
    /// How many images a turn has.
    const TURN: usize = 14;
    let center = stage.feet();
    let (mut reach, mut angle) = (0.0, PI / 2.0);
    stage.puppet(|player| player.play("spin"));
    stage.double(her, |her| {
        her.moves.play("spin");
        her.facing = Facing::Right;
    });
    while spins.get() || reach > 0.0 {
        let delta = stage.delta();
        reach = approach(reach, if spins.get() { 1.0 } else { 0.0 }, delta * 4.0);
        let image = (angle / TAU * TURN as f32 + 10.0) as usize;
        let x = angle.sin() * cube_out(reach) * 32.0;
        let y = angle.cos() * reach * 8.0;
        stage.puppet(|player| {
            player.frame = Some(PlayerFrame::At(image % TURN));
            player.place(shifted(center, -x, -y));
        });
        stage.double(her, |her| her.moves.frame = Some((image + 7) % TURN));
        stage.place(her, shifted(center, x, y));
        angle -= delta * 2.0;
        if angle <= 0.0 {
            angle += TAU;
        }
        frame().await;
    }
}

fn end_flight_to_moon(stage: &Shared) {
    stage.drop_double();
    stage.set_dashes(2);
    let origin = stage.get().origin;
    stage.puppet(|player| player.place(origin));
}

// The moon

fn begin_moon(stage: &Shared) {
    stage.puppet(|_| ());
    stage.act(Action::CancelWipe);
    stage.start_wipe(0.5, false);
    let stage = &mut *stage.get();
    // It joins the level with the scene, and so moves at once.
    if let Some(wipe) = &mut stage.wipe {
        wipe.is_new = false;
    }
    stage.veil = Shade {
        opacity: 1.0,
        white: false,
    };
}

async fn land_on_moon(stage: Shared, id: Id) {
    let view_x = stage.get().moon_view;
    stage.puppet(|player| {
        player.visible = false;
        player.active = false;
    });
    stage.set_dashes(2);
    let hold = |_| {
        if let Some(wipe) = &mut stage.get().wipe {
            wipe.percent = 0.0;
        }
    };
    stage.over(0.9, hold).await;
    let fading = stage.clone();
    stage.spawn(id, async move {
        while fading.get().veil.opacity > 0.0 {
            let step = fading.delta() / 5.0;
            let mut stage = fading.get();
            stage.veil.opacity = approach(stage.veil.opacity, 0.0, step);
            drop(stage);
            frame().await;
        }
    });
    let corner = stage.get().corner();
    stage.move_camera(shifted(corner, -100.0, 0.0));
    let view = point(view_x, stage.camera().y);
    nested(stage.camera_to(view, 6.0, sine_out)).await;
    let bird = stage.get().map_bird;
    if let Some((entity, bird)) = bird {
        nested(stage.startle_and_fly_away(bird)).await;
        stage.act(Action::DoNotLoad(entity));
        stage.get().map_bird = None;
    }
    stage.wait(0.5).await;
    let spawn = stage.nearest_spawn();
    stage.puppet(|player| {
        player.speed = Vec2::ZERO;
        player.place(spawn);
        player.active = true;
        player.state = State::MoonJump;
    });
    stage.spawn(PLAYER, jump_to_moon(stage.clone()));
    let bottom = stage.get().bottom();
    while stage.body().hitbox.y > bottom {
        frame().await;
    }
    stage.wait(0.2).await;
    stage.sound(
        "event:/new_content/char/madeline/screenentry_lowgrav",
        stage.feet(),
    );
    while stage.puppet(|player| player.state == State::MoonJump) {
        frame().await;
    }
    stage.puppet(|player| player.place(whole(player.position())));
    stage.drop_in_room();
    stage.puppet(Puppet::reset);
    stage.wait(0.5).await;
    nested(async {
        stage.set_max_dashes(1);
        stage.set_dashes(1);
        let feet = stage.feet();
        let her = stage.bring_double(feet, Facing::Right);
        stage.ripple(stage.body().center(), 0.5);
        stage.sound("event:/char/badeline/maddy_split", feet);
        let aside = shifted(feet, -16.0, -16.0);
        nested(stage.float_to(her, aside, false, Some(Facing::Right), false)).await;
        stage.face(Facing::Left);
        frame().await;
    })
    .await;
    let cues = &[Cue::BadelineTurns, Cue::BadelineLeavesMoon];
    stage.say(Line::Landing, cues).await;
    stage.end_scene(false);
}

/// The player's own flight from below the room.
async fn jump_to_moon(stage: Shared) {
    let start = stage.feet();
    let below = (stage.get().bottom() + 16) as f32;
    stage.puppet(|player| {
        player.facing = Facing::Right;
        player.speed = Vec2::ZERO;
        player.visible = false;
        player.place(point(start.x, below));
    });
    stage.wait(0.5).await;
    nested(stage.land_from_below(start)).await;
    // They are free until the scene goes on in the next tick.
    stage.puppet(|player| {
        player.state = State::Normal;
        player.play("idle");
    });
    stage.get().follow();
}

async fn turn_badeline(stage: &Shared) {
    stage.wait(0.1).await;
    let her = stage.her();
    let mut side = Facing::Left;
    stage.double(her, |her| {
        side = facing(-her.facing.sign());
        her.facing = side;
        her.scale = 1.2;
    });
    let swaying = stage.clone();
    let mut sway = Wiggle {
        seconds: 0.5,
        frequency: 3.0,
        time: 0.0,
    };
    let scene = stage.scene_id();
    stage.spawn(scene, async move {
        while let Some(sway) = sway.update(swaying.delta()) {
            swaying.double(her, |her| {
                her.facing = side;
                her.scale = 1.0 + 0.2 * sway;
            });
            frame().await;
        }
    });
    // The original plays this one for both sides.
    stage.sound("event:/char/badeline/jump_wall_left", stage.at(her));
    stage.wait(0.6).await;
}

fn end_moon(stage: &Shared) {
    stage.set_max_dashes(1);
    stage.set_dashes(1);
    stage.set_depth(PLAYER, 0);
    let spawn = whole(shifted(stage.nearest_spawn(), 0.0, -32.0));
    stage.puppet(|player| {
        player.speed = Vec2::ZERO;
        player.place(spawn);
    });
    stage.drop_in_room();
    stage.release();
    stage.drop_double();
    let bird = stage.get().map_bird.take();
    if let Some((entity, bird)) = bird {
        stage.remove(bird);
        stage.act(Action::DoNotLoad(entity));
    }
    let y = stage.camera().y;
    let view = point(stage.get().moon_view, y);
    stage.move_camera(view);
    stage.set_flag(MOON_FLAG, true);
}

// The hub

const LOCKS_APPEAR: [&str; 5] = [
    "event:/new_content/game/10_farewell/locked_door_appear_1",
    "event:/new_content/game/10_farewell/locked_door_appear_2",
    "event:/new_content/game/10_farewell/locked_door_appear_3",
    "event:/new_content/game/10_farewell/locked_door_appear_4",
    "event:/new_content/game/10_farewell/locked_door_appear_5",
];

async fn show_hub(stage: Shared, id: Id, spawn: Point) {
    if stage.body().holding {
        stage.act(Action::ThrowHeld);
        // DummyAutoAnimate can replace this pose on the next player turn.
        stage.puppet(|player| player.play("throw"));
    }
    stage.puppet(|player| player.leads_camera = true);
    while !stage.on_ground() {
        frame().await;
    }
    stage.puppet(|player| player.leads_camera = false);
    stage.wait(0.1).await;
    stage.puppet(|player| player.act("lookUp"));
    stage.wait(0.25).await;
    let room = stage.get().bounds;
    let (top, bottom) = (room.y as f32, (room.y + room.height) as f32);
    let perch = point(spawn.x, top + 190.0);
    let bird = stage.add(NEAR, perch, Part::HubBird(Sprite::new(&BIRD_HOVER)));
    stage.get().bird = Some(bird);
    let event = "event:/new_content/game/10_farewell/bird_camera_pan_up";
    stage.sound(event, Point::default());
    let view = point(spawn.x - 160.0, top + 100.0);
    nested(stage.camera_to(view, 2.0, cube_in_out)).await;
    nested(stage.wait(0.5)).await;
    let (panning, view) = (stage.clone(), point(stage.camera().x, top));
    stage.spawn(id, async move {
        panning.wait(0.1).await;
        panning.camera_to(view, 0.8, cube_in_out).await;
    });
    nested(async {
        let event = "event:/new_content/game/10_farewell/bird_fly_uptonext";
        stage.start_sound(Voice::HubBird, event, stage.at(bird));
        stage.play(bird, &BIRD_FLY_UP);
        let mut speed = -32.0;
        while stage.at(bird).y > top - 32.0 {
            let delta = stage.delta();
            speed -= 400.0 * delta;
            stage.place(bird, shifted(stage.at(bird), 0.0, speed * delta));
            frame().await;
        }
    })
    .await;
    stage.drop_bird();
    stage.wait(0.5).await;
    let (panning, view) = (stage.clone(), point(stage.camera().x, bottom - 180.0));
    stage.spawn(id, async move {
        panning.camera_to(view, 6.0, sine_in_out).await;
    });
    let zooming = stage.clone();
    stage.spawn(id, async move {
        zooming.zoom_to(point(160.0, 90.0), 1.5, 6.0).await;
    });
    let mut time = 0.0;
    while time < 6.0 {
        stage.get().show_locks();
        frame().await;
        time += stage.delta();
    }
    stage.wait(0.5).await;
    if stage.get().hub.booster.is_some() {
        stage.get().hub.booster = Some(true);
        stage.act(Action::AppearBooster);
    }
    stage.wait(0.3).await;
    nested(stage.zoom_back(0.3)).await;
    stage.end_scene(false);
}

fn end_hub(stage: &Shared, skipped: bool) {
    if skipped {
        for lock in 1..=LOCKS_APPEAR.len() {
            stage.act(Action::StopSound(Voice::Lock(lock as u8)));
        }
        stage.act(Action::StopSound(Voice::HubBird));
    }
    stage.get().show_hub_at_once();
    stage.drop_bird();
    let spawn = stage.get().origin;
    stage.puppet(|player| {
        if skipped {
            player.place(spawn);
        }
        player.speed = Vec2::ZERO;
    });
    stage.release();
    let bottom = stage.get().bottom();
    let view = point(stage.camera().x, (bottom - 180) as f32);
    stage.move_camera(view);
    stage.set_flag(HUB_FLAG, true);
    stage.reset_zoom();
}

// The bird

/// The bird carries the player along its nodes.
async fn carry(stage: &Shared, bird: Id) {
    let mut nodes = Vec::new();
    let mut crashes = false;
    stage.fling(bird, |fling| {
        fling.is_silent = true;
        fling.sheds = true;
        nodes = fling.nodes.clone();
        crashes = fling.crashes;
    });
    let event = if crashes {
        "event:/new_content/game/10_farewell/bird_crashscene_start"
    } else {
        "event:/new_content/game/10_farewell/bird_flappyscene"
    };
    stage.start_sound(Voice::Crash, event, stage.at(bird));
    stage.puppet(|player| {
        player.falls = false;
        player.leads_camera = true;
        player.act("jumpSlow_carry");
        player.speed = Vec2::ZERO;
        player.facing = Facing::Right;
    });
    stage.act(Action::Effect(Effect::Freeze(0.1)));
    stage.shake(0.3);
    let zooming = stage.clone();
    stage.spawn(bird, async move {
        zooming.zoom_to(point(140.0, 120.0), 1.5, 4.0).await;
    });
    let mut flap: f32 = 0.0;
    // It crashes before the last node, where it waits later on.
    let stops = nodes.len().saturating_sub(1);
    for (index, &to) in nodes[..stops].iter().enumerate() {
        let from = stage.at(bird);
        let control = shifted(lerp_point(from, to, 0.5), 0.0, -24.0);
        let along = |amount: f32| curve(from, to, control, amount);
        let length: f32 = (1..=32)
            .map(|step| distance(along((step - 1) as f32 / 32.0), along(step as f32 / 32.0)))
            .sum();
        let rises = to.y < from.y;
        let mut seconds = length / 100.0 * if rises { 1.1 } else { 0.8 };
        stage.sprite(bird, |sprite| sprite.rate = if rises { 2.0 } else { 1.0 });
        if !crashes {
            // These follow the music.
            match index {
                0 => seconds = 0.7,
                1 | 2 => seconds += 0.191,
                _ => {}
            }
        }
        stage
            .over(seconds, |progress| {
                flap += stage.delta() * 10.0;
                let at = floor(shifted(along(progress), 0.0, flap.sin() * 8.0));
                stage.place(bird, at);
                let mut image = 0;
                stage.sprite(bird, |sprite| image = sprite.frame);
                let (x, y) = match image {
                    1 => (3.0, 9.0),
                    2 => (1.0, 10.0),
                    3 => (1.0, 11.0),
                    4 => (3.0, 13.0),
                    5 => (4.0, 15.0),
                    _ => (2.0, 10.0),
                };
                stage.puppet(|player| player.place(shifted(at, x, y)));
            })
            .await;
        stage.shake(0.3);
    }
    stage.sprite(bird, |sprite| sprite.rate = 1.0);
    stage.act(Action::Effect(Effect::Freeze(0.05)));
    frame().await;
    stage.shake(0.3);
    stage.flash(1.0, false);
    stage.fling(bird, |fling| {
        fling.is_silent = false;
        fling.sheds = false;
    });
}

/// The bird is on its way in, and then hovers up and down.
async fn fly_in(stage: Shared, bird: Id, to: Point) {
    let from = stage.at(bird);
    let event = "event:/new_content/game/10_farewell/bird_flappyscene_entry";
    stage.start_sound(Voice::Bird, event, from);
    stage.play(bird, &BIRD_FLY);
    let mut progress = 0.0;
    while progress < 1.0 {
        stage.place(bird, lerp_point(from, to, sine_out(progress)));
        frame().await;
        progress += stage.delta() * 0.3;
    }
    stage.play(bird, &BIRD_HOVER);
    let mut sway: f32 = 0.0;
    loop {
        stage.place(bird, shifted(to, 0.0, sway.sin() * 8.0));
        sway += stage.delta() * 2.0;
        frame().await;
    }
}

async fn speed_time_up(stage: &Shared) {
    while stage.get().time_rate < 1.0 {
        let step = 4.0 * stage.delta();
        let mut stage = stage.get();
        stage.time_rate = approach(stage.time_rate, 1.0, step);
        drop(stage);
        frame().await;
    }
}

impl Shared {
    /// The player slides to a stop.
    fn slide(&self, brake: f32) {
        let step = brake * self.delta();
        self.puppet(|player| player.speed.x = approach(player.speed.x, 0.0, step));
    }

    fn kick_dust(&self) {
        if self.on_interval(0.1) {
            self.emit(Particle::DustInFront, 2, self.feet(), (4.0, 0.0));
        }
    }
}

async fn miss_bird(stage: Shared, id: Id, fling: Id) {
    stage.act(Action::SetMusicParameter("bird_grab", 1.0));
    let event = "event:/new_content/music/lvl10/cinematic/bird_crash_first";
    stage.start_sound(Voice::CrashMusic, event, Point::default());
    nested(carry(&stage, fling)).await;
    let bird = stage.bring_bird(stage.at(fling), &BIRD_IDLE, -1.0);
    stage.remove(fling);
    frame().await;
    stage.reset_zoom();
    stage.shake(0.5);
    stage.puppet(|player| {
        player.place(floor(player.position()));
        player.falls = true;
        player.animates = false;
        player.slows = false;
        player.leads_camera = true;
        player.speed = vec2(200.0, 200.0);
    });
    stage.place(bird, shifted(stage.at(bird), 16.0, 0.0));
    let flying = stage.clone();
    stage.spawn(bird, async move {
        flying.startle(bird, None, 0.5, (3.0, 0.25)).await;
    });
    stage.alarm(id, 0.1, move |stage| {
        stage.play(bird, &BIRD_STRUGGLE);
        stage.alarm(id, 0.8, move |stage| {
            let flying = stage.clone();
            stage.spawn(id, async move { flying.fly_away(bird, 0.2).await });
            stage.place(bird, shifted(stage.at(bird), 0.0, -4.0));
        });
    });
    stage.drop_player(1, |_| true);
    stage.get().time_rate = 0.5;
    stage.puppet(|player| player.act("roll"));
    while stage.body().speed.x != 0.0 {
        stage.slide(120.0);
        stage.kick_dust();
        frame().await;
    }
    speed_time_up(&stage).await;
    stage.puppet(|player| {
        player.speed.x = 0.0;
        player.slows = true;
    });
    stage.wait(0.25).await;
    let zooming = stage.clone();
    let zoom = stage.spawn(id, async move {
        zooming.zoom_to(point(160.0, 110.0), 1.5, 6.0).await;
    });
    stage.get().task = Some(zoom);
    stage.wait(1.5).await;
    stage.puppet(|player| player.act("rollGetUp"));
    stage.wait(0.5).await;
    stage.puppet(|player| player.leads_camera = false);
    let cues = &[
        Cue::StandUpAndTurn,
        Cue::StepLeft,
        Cue::StepRight,
        Cue::FlickerSky,
        Cue::OpenSky,
    ];
    stage.say(Line::MissBird, cues).await;
    stage.set_music(PART_THREE, Some(VOID_SPIRAL));
    stage.end_scene(false);
}

async fn stand_up_and_turn(stage: &Shared) {
    let zoom = stage.get().task;
    stage.ended(zoom).await;
    stage.wait(0.2).await;
    stage.sound("event:/char/madeline/stand", stage.feet());
    stage.puppet(|player| {
        player.animates = true;
        player.play("idle");
    });
    stage.wait(0.2).await;
    stage.face(Facing::Left);
    stage.wait(0.5).await;
}

fn glitch_action(event: glitch::Event) -> Action {
    match event {
        glitch::Event::Value(value) => Action::Glitch(value),
        glitch::Event::Force(on) => Action::GlitchForce(on),
        glitch::Event::Fade { value, max } => Action::GlitchFade { value, max },
    }
}

async fn flicker_sky(stage: &Shared) {
    stage.wait(0.5).await;
    let event = "event:/new_content/game/10_farewell/glitch_medium";
    stage.sound(event, Point::default());
    nested(async {
        let flashes = !stage.get().input.disable_flashes;
        let mut routine = glitch::Routine::from_seconds(0.5, false, flashes);
        for event in routine.start() {
            stage.act(glitch_action(event));
        }
        while routine.is_running() {
            frame().await;
            for event in routine.tick(stage.delta()) {
                stage.act(glitch_action(event));
            }
        }
    })
    .await;
    nested(stage.walk_to(stage.feet().x - 8.0, true)).await;
    stage.wait(0.4).await;
}

async fn open_sky(stage: &Shared) {
    stage.wait(0.2).await;
    stage.reset_zoom();
    stage.flash(1.0, false);
    stage.shake(0.4);
    let (x, top) = (stage.feet().x, stage.get().bounds.y as f32);
    stage.strike_down(point(x, top), 80, 240.0, 0.0);
    stage.strike_down(point(x - 100.0, top), 90, 240.0, 0.5);
    stage.sound(LIGHTNING_STRIKES, Point::default());
    stage.set_off_room();
    stage.set_music(PART_THREE, Some(VOID_SPIRAL));
    stage.wait(1.2).await;
}

const LIGHTNING_STRIKES: &str = "event:/new_content/game/10_farewell/lightning_strike";

fn end_missed_bird(stage: &Shared, skipped: bool) {
    stage.act(Action::StopSound(Voice::CrashMusic));
    stage.get().time_rate = 1.0;
    stage.set_flag(MISSED_FLAG, true);
    if skipped {
        stage.jump_to_skip_node();
        stage.act(Action::StopSound(Voice::Crash));
        stage.drop_fling();
        stage.drop_bird();
        stage.set_off_room();
        stage.set_music(PART_THREE, Some(VOID_SPIRAL));
    }
    stage.puppet(|player| player.speed = Vec2::ZERO);
    stage.release();
}

async fn catch_bird(stage: Shared, fling: Id) {
    let event = "event:/new_content/music/lvl10/cinematic/bird_crash_second";
    stage.act(Action::PlayMusic(Some(event)));
    stage.show_orb(false);
    nested(carry(&stage, fling)).await;
    stage.play(fling, &BIRD_HURT);
    stage.place(fling, shifted(stage.at(fling), 8.0, 0.0));
    stage.drop_player(1, |_| true);
    while stage.is_stuck() {
        stage.puppet(|player| player.place(shifted(player.position(), 0.0, -1.0)));
    }
    stage.get().time_rate = 0.65;
    let ground = stage.feet().y;
    stage.set_dashes(1);
    stage.puppet(|player| {
        player.act("roll");
        player.speed.x = 200.0;
        player.slows = false;
    });
    stage
        .over(1.0, |progress| {
            stage.slide(160.0);
            if stage.body().speed.x != 0.0 {
                stage.kick_dust();
            }
            let step = stage.delta() * 80.0 * cube_out(1.0 - progress);
            stage.place(fling, point(stage.at(fling).x + step, ground));
        })
        .await;
    stage.puppet(|player| {
        player.speed.x = 0.0;
        player.slows = true;
        player.falls = true;
    });
    stage.wait(0.25).await;
    speed_time_up(&stage).await;
    stage.puppet(|player| player.leads_camera = false);
    stage.wait(0.6).await;
    stage.puppet(|player| player.act("rollGetUp"));
    stage.wait(0.8).await;
    stage.set_music(RECONCILIATION, None);
    let cues = &[
        Cue::BirdIsHurt,
        Cue::BirdGetsUp,
        Cue::GoToBird,
        Cue::GoToBirdAgain,
        Cue::BadelineAtCrash,
        Cue::StepBack,
        Cue::SitDown,
        Cue::Hug,
        Cue::StandUp,
        Cue::LookToBird,
    ];
    stage.say(Line::CatchBird, cues).await;
    nested(stage.zoom_back(0.5)).await;
    stage.vanish();
    stage.wait(0.5).await;
    let orb = stage.get().boost;
    if let Some(orb) = orb {
        stage.ripple(stage.at(orb), 0.5);
        stage.sound(ORB_APPEARS, stage.at(orb));
        stage.show_orb(true);
        stage.wait(0.2).await;
    }
    stage.end_scene(false);
}

/// The bird on the ground jerks.
async fn twitch(stage: &Shared, event: &'static str) {
    let bird = stage.get().fling.expect("the bird lies here");
    let mut height = 1.6;
    stage.sprite(bird, |sprite| sprite.scale.1 = height);
    stage.sound(event, stage.at(bird));
    while height > 1.0 {
        height = approach(height, 1.0, 2.0 * stage.delta());
        stage.sprite(bird, |sprite| sprite.scale.1 = height);
        frame().await;
    }
}

async fn bird_is_hurt(stage: &Shared) {
    stage.wait(0.8).await;
    let first = "event:/new_content/game/10_farewell/bird_crashscene_twitch_1";
    nested(twitch(stage, first)).await;
    stage.wait(0.4).await;
    let second = "event:/new_content/game/10_farewell/bird_crashscene_twitch_2";
    nested(twitch(stage, second)).await;
    stage.wait(0.5).await;
}

async fn bird_gets_up(stage: &Shared) {
    stage.wait(0.6).await;
    let third = "event:/new_content/game/10_farewell/bird_crashscene_twitch_3";
    nested(twitch(stage, third)).await;
    stage.wait(0.8).await;
    let fallen = stage.get().fling.expect("the bird lies here");
    let at = stage.at(fallen);
    let event = "event:/new_content/game/10_farewell/bird_crashscene_recover";
    stage.sound(event, at);
    stage.drop_fling();
    let bird = stage.bring_bird(at, &BIRD_RECOVER, 1.0);
    stage.wait(0.6).await;
    stage.turn_bird(bird, -1.0);
    stage.play(bird, &BIRD_IDLE);
    stage.place(bird, shifted(stage.at(bird), 3.0, 0.0));
    stage.wait(0.4).await;
    nested(stage.caw(bird)).await;
}

impl Shared {
    fn bird(&self) -> Id {
        let bird = self.get().bird;
        bird.expect("the bird is in the scene")
    }

    /// The player walks this far while the scene goes on.
    fn walk_meanwhile(&self, x: f32) {
        let (stage, target) = (self.clone(), self.feet().x + x);
        self.spawn(self.scene_id(), async move {
            stage.walk_to(target, false).await;
        });
    }

    async fn walk_by(&self, x: i32, backwards: bool, pace: f32) {
        let target = self.feet().x as i32 + x;
        nested(self.walk_to_exactly(target, backwards, pace)).await;
    }

    fn fly_meanwhile(&self, bird: Id, target: Point, slowness: f32) {
        let stage = self.clone();
        self.spawn(self.scene_id(), async move {
            stage.fly_to(bird, target, slowness, false).await;
        });
    }

    /// The bird waits here until the lightning is off, and flies on.
    fn bring_waiting_bird(&self, at: Point, delay: f32) {
        let bird = self.bring_bird(at, &BIRD_IDLE, 1.0);
        let stage = self.clone();
        self.spawn(bird, async move {
            stage.play(bird, &BIRD_STRUGGLE);
            while stage.get().input.has_lightning {
                frame().await;
            }
            if delay > 0.0 {
                stage.wait(delay).await;
            }
            stage.play(bird, &BIRD_FLY);
            stage.fly_out(bird, (20.0, -10.0), (140.0, -10.0), 0).await;
        });
    }
}

async fn go_to_bird(stage: &Shared) {
    stage.puppet(|player| player.animates = true);
    stage.wait(0.25).await;
    let bird = stage.bird();
    nested(stage.caw(bird)).await;
    stage.walk_meanwhile(20.0);
    stage.wait(0.1).await;
    stage.sound("event:/game/general/bird_startle", stage.at(bird));
    let event = "event:/new_content/game/10_farewell/bird_crashscene_relocate";
    nested(stage.startle(bird, Some(event), 0.8, (1.0, 1.0))).await;
    let target = shifted(stage.feet(), 80.0, 0.0);
    nested(stage.fly_to(bird, target, 3.0, false)).await;
}

async fn go_to_bird_again(stage: &Shared) {
    let bird = stage.bird();
    let event = "event:/new_content/game/10_farewell/bird_crashscene_leave";
    stage.sound(event, stage.at(bird));
    let perch = stage.get().perch;
    stage.fly_meanwhile(bird, perch, 2.0);
    nested(stage.walk_to(stage.feet().x + 20.0, false)).await;
    stage.set_snapshot(Snapshot::SilentWings, true);
    stage.wait(0.8).await;
    stage.drop_bird();
    stage.bring_waiting_bird(perch, 1.0);
}

async fn badeline_at_crash(stage: &Shared) {
    stage.walk_by(20, false, 0.5).await;
    let at = shifted(stage.feet(), 24.0, -8.0);
    stage.bring_double(at, Facing::Left);
    stage.ripple(shifted(at, 0.0, -4.0), 0.5);
    stage.sound("event:/char/badeline/maddy_split", stage.feet());
    stage.wait(0.2).await;
}

async fn sit_down(stage: &Shared) {
    stage.wait(0.5).await;
    stage.walk_by(-16, false, 0.25).await;
    stage.puppet(|player| player.act("sitDown"));
    stage.wait(1.5).await;
}

async fn hug(stage: &Shared) {
    stage.wait(1.0).await;
    let her = stage.her();
    let down = shifted(stage.at(her), 0.0, 8.0);
    nested(stage.float_to(her, down, true, None, true)).await;
    stage.double(her, |her| {
        her.floatness = 0.0;
        her.has_moods = false;
        her.moves.play("idle");
    });
    stage.sound("event:/char/badeline/landing", stage.at(her));
    stage.wait(0.5).await;
    nested(stage.walk_double_to(her, stage.feet().x - 9.0, 40.0)).await;
    stage.double(her, |her| her.facing = Facing::Right);
    stage.wait(0.2).await;
    stage.sound("event:/char/badeline/duck", stage.at(her));
    // Behind the player.
    stage.set_depth(her, 5);
    stage.double(her, |her| her.moves.play("hug"));
    stage.wait(1.0).await;
}

async fn stand_up(stage: &Shared) {
    let her = stage.her();
    stage.sound("event:/char/badeline/stand", stage.at(her));
    nested(stage.walk_double_to(her, stage.at(her).x - 8.0, WALK_SPEED)).await;
    stage.double(her, |her| her.facing = Facing::Right);
    stage.wait(0.2).await;
    stage.puppet(|player| player.animates = true);
    stage.act(Action::FadeColorGrade {
        grade: "none",
        speed: 0.25,
    });
    stage.wait(0.25).await;
}

async fn look_to_bird(stage: &Shared) {
    stage.set_snapshot(Snapshot::SilentWings, false);
    let her = stage.her();
    let event = "event:/new_content/char/badeline/birdcrash_scene_float";
    stage.sound(event, stage.at(her));
    let (floating, beside) = (stage.clone(), shifted(stage.feet(), -16.0, -16.0));
    stage.spawn(stage.scene_id(), async move {
        let turns = Some(Facing::Right);
        floating.float_to(her, beside, true, turns, false).await;
    });
    stage.face(Facing::Right);
    nested(async {
        let from = stage.get().zoom;
        let focus = shifted(from.focus, 70.0, 0.0);
        let step = |progress| {
            let eased = sine_in_out(progress);
            stage.get().zoom = Zoom {
                factor: lerp(from.factor, 1.5, eased),
                focus: lerp_point(from.focus, focus, eased),
            };
        };
        stage.over(1.0, step).await;
        stage.get().zoom = Zoom { factor: 1.5, focus };
    })
    .await;
    // The original means to wait for 0.4 seconds, but writes it as a `double`,
    // for which its coroutines wait a single frame.
    frame().await;
}

fn end_caught_bird(stage: &Shared, skipped: bool) {
    stage.set_snapshot(Snapshot::SilentWings, false);
    if skipped {
        stage.get().time_rate = 1.0;
        stage.jump_to_skip_node();
        stage.act(Action::CheckLightning);
        stage.set_music(RECONCILIATION, None);
    }
    stage.puppet(|player| player.speed = Vec2::ZERO);
    stage.release();
    stage.show_orb(true);
    stage.drop_double();
    stage.act(Action::StopSound(Voice::Crash));
    stage.drop_fling();
    if skipped {
        stage.drop_bird();
        let perch = stage.get().perch;
        stage.bring_waiting_bird(perch, 1.0);
        stage.act(Action::SetColorGrade("none"));
    }
    stage.reset_zoom();
}

impl Shared {
    fn show_orb(&self, on: bool) {
        let orb = self.get().boost;
        if let Some(orb) = orb {
            self.entity(orb, |entity| (entity.active, entity.visible) = (on, on));
            self.boost(orb, |boost| boost.collides = on);
        }
    }

    fn drop_fling(&self) {
        let fling = self.get().fling.take();
        if let Some(fling) = fling {
            self.remove(fling);
        }
    }

    fn is_stuck(&self) -> bool {
        let stage = self.get();
        stage.world.solid_at(stage.body().hitbox).is_some()
    }

    /// Where skipping either flight leaves the player.
    fn jump_to_skip_node(&self) {
        let node = self.get().skip_node;
        if let Some(node) = node {
            self.puppet(|player| player.place(floor(node)));
            let view = self.get().camera_target();
            self.move_camera(view);
        }
    }

    /// The black hole opens over the room, which shakes.
    fn set_off_room(&self) {
        let trigger = {
            let mut stage = self.get();
            if let Some(node) = stage.skip_node {
                stage.actions.push(Action::Quake(node.x));
            }
            stage.glitch.take()
        };
        let Some((length, glitches, stays)) = trigger else {
            return;
        };
        if glitches {
            // Invoke adds InternalGlitchRoutine to the trigger. Its first room
            // update yields the nested GlitchRoutine. Neither runs during a skip.
            let id = self.add(0, Point::default(), Part::Stagehand);
            let stage = self.clone();
            self.spawn(id, async move {
                frame().await;
                stage.act(Action::GlitchBackground { length, stays });
                stage.remove(id);
            });
        } else if !stays {
            self.act(Action::ShowBlackHole(false));
        }
    }
}

// Badeline helps

async fn badeline_helps(stage: Shared) {
    let spawn = stage.nearest_spawn();
    stage.set_dashes(2);
    stage.puppet(|player| player.falls = false);
    let event = "event:/new_content/char/madeline/screenentry_stubborn";
    stage.start_sound(Voice::Landing, event, stage.feet());
    nested(stage.land_from_below(spawn)).await;
    let focus = point(spawn.x - stage.camera().x, 134.0);
    nested(stage.zoom_to(focus, 2.0, 0.5)).await;
    stage.wait(1.0).await;
    nested(async {
        stage.start_cassette_music();
        stage.sound("event:/char/badeline/maddy_split", stage.feet());
        let center = stage.body().center();
        let her = stage.bring_double(center, Facing::Left);
        stage.ripple(shifted(center, 0.0, -4.0), 0.5);
        stage.set_dashes(1);
        let aside = shifted(center, 18.0, -10.0);
        nested(stage.float_to(her, aside, false, Some(Facing::Left), false)).await;
        stage.wait(0.2).await;
        stage.face(Facing::Right);
        frame().await;
    })
    .await;
    stage.wait(0.3).await;
    let cues = &[Cue::TurnAway, Cue::TurnBack, Cue::StepForward];
    stage.say(Line::HelpingHand, cues).await;
    nested(async {
        stage.wait(0.2).await;
        stage.vanish();
        stage.wait(0.2).await;
    })
    .await;
    nested(stage.zoom_back(0.5)).await;
    stage.end_scene(false);
}

fn end_help(stage: &Shared, skipped: bool) {
    stage.set_max_dashes(1);
    stage.set_dashes(1);
    stage.set_depth(PLAYER, 0);
    let spawn = stage.nearest_spawn();
    {
        let stage = &mut *stage.get();
        let body = stage.look;
        let player = stage.puppet.get_or_insert_with(|| Puppet::new(&body));
        player.speed = Vec2::ZERO;
        player.place(shifted(spawn, 0.0, -12.0));
        player.actor.move_exact(&stage.world, Axis::Y, 100);
    }
    stage.release();
    stage.drop_double();
    stage.reset_zoom();
    stage.set_flag(HELPED_FLAG, true);
    if skipped {
        stage.act(Action::StopSound(Voice::Landing));
        stage.start_cassette_music();
        stage.act(Action::SetColorGrade("feelingdown"));
    }
}

impl Shared {
    fn start_cassette_music(&self) {
        let mut stage = self.get();
        if stage.music.as_deref() != Some(CASSETTE_MUSIC) {
            stage.music = Some(CASSETTE_MUSIC.into());
            let sixteenth_note = stage.input.sixteenth_note;
            stage
                .actions
                .push(Action::PlayCassetteMusic { sixteenth_note });
        }
    }
}

// The last room

async fn enter_last_room(stage: Shared, first: bool) {
    stage.puppet(|_| ());
    if first {
        stage.walk_by(16, false, 1.0).await;
        stage.wait(0.5).await;
    } else {
        stage.puppet(|player| {
            player.act("sitDown");
            player.frame = Some(PlayerFrame::Last);
        });
        stage.wait(1.25).await;
    }
    nested(async {
        let at = shifted(stage.feet(), 18.0, -8.0);
        stage.bring_double(at, Facing::Left);
        stage.ripple(shifted(at, 0.0, -4.0), 0.5);
        stage.sound("event:/char/badeline/maddy_split", at);
        frame().await;
    })
    .await;
    let line = if first {
        Line::LastRoom
    } else {
        Line::LastRoomAgain
    };
    stage.say(line, &[]).await;
    nested(async {
        stage.wait(0.2).await;
        stage.vanish();
        stage.wait(0.5).await;
        stage.face(Facing::Right);
    })
    .await;
    stage.end_scene(false);
}

fn end_last_room(stage: &Shared, first: bool, skipped: bool) {
    stage.set_max_dashes(1);
    stage.release();
    if !first && !skipped {
        stage.sound("event:/char/madeline/stand", stage.feet());
    }
    stage.drop_double();
}

// Badeline's orb, and the last launch

impl Shared {
    /// An orb that stays here.
    fn add_orb(&self, at: Point) {
        let id = self.add(TOP, at, Part::Boost(Boost::new(vec![at])));
        self.get().boost = Some(id);
    }

    /// The orb goes on to its next stop.
    fn send_orb_on(&self, id: Id) {
        let from = self.at(id);
        let mut to = from;
        self.boost(id, |boost| {
            to = boost.nodes[boost.node];
            boost.stretch = Some(Stretch {
                scale: (1.0, 1.0),
                rotation: (to.y - from.y).atan2(to.x - from.x),
            });
        });
        let seconds = (distance(from, to) / 320.0).min(3.0);
        self.tween(id, seconds, move |stage, progress| {
            let eased = sine_in_out(progress);
            let at = lerp_point(from, to, eased);
            stage.place(id, at);
            let there_and_back = 1.0 - (eased * 2.0 - 1.0).abs();
            stage.boost(id, |boost| {
                if let Some(stretch) = &mut boost.stretch {
                    stretch.scale = (1.0 + there_and_back * 2.0, 1.0 - there_and_back * 0.75);
                }
            });
            stage.act(Action::MoveSound {
                voice: Voice::Boost,
                at,
            });
            if eased < 0.9 && stage.on_interval(0.03) {
                stage.act(Action::BoostTrail);
                stage.emit(Particle::BoostMove, 1, at, (4.0, 4.0));
            }
            if progress == 1.0 {
                stage.land_orb(id);
            }
        });
        let event = "event:/char/badeline/booster_relocate";
        self.start_sound(Voice::Boost, event, from);
    }

    fn land_orb(&self, id: Id) {
        let at = self.at(id);
        let room = self.get().bounds;
        if at.x >= (room.x + room.width) as f32 {
            self.remove(id);
            return;
        }
        self.boost(id, |boost| {
            boost.travels = false;
            boost.stretch = None;
            boost.shows_orb = true;
            boost.collides = true;
        });
        self.sound("event:/char/badeline/booster_reappear", at);
    }

    /// Moves the player towards a point, up to what is in the way.
    fn pull_player(&self, to: Point) {
        let stage = &mut *self.get();
        if let Some(player) = &mut stage.puppet {
            let [x, y] = player.actor.remainder;
            let feet = player.position();
            player.between = None;
            let world = &stage.world;
            // The sums round as in the original, which can decide a pixel.
            let exact = shifted(feet, x, y);
            player.actor.move_by(world, Axis::X, to.x - exact.x);
            player.actor.move_by(world, Axis::Y, to.y - exact.y);
        }
    }
}

/// Badeline throws the player up.
async fn throw_up(stage: Shared, id: Id) {
    let at = stage.at(id);
    let (mut arrives, mut is_last, mut is_golden, mut has_words) = (false, false, false, false);
    stage.boost(id, |boost| {
        boost.holds = true;
        boost.travels = true;
        boost.node += 1;
        boost.shows_orb = false;
        boost.lean = Point::default();
        boost.collides = false;
        arrives = boost.node >= boost.nodes.len();
        (is_last, is_golden, has_words) = (boost.is_last, boost.is_golden, boost.has_words);
    });
    let completes = arrives && (is_golden || is_last && !stage.get().input.has_golden);
    let event = match (is_last, arrives) {
        (true, _) => "event:/new_content/char/badeline/booster_finalfinal_part1",
        (false, false) => "event:/char/badeline/booster_begin",
        (false, true) => "event:/char/badeline/booster_final",
    };
    stage.sound(event, at);
    stage.act(Action::DropHeld);
    stage.puppet(|player| {
        player.animates = false;
        player.falls = false;
        player.speed = Vec2::ZERO;
    });
    let (dashes, max) = stage.get().dash_counts();
    if max > 1 {
        stage.set_dashes(1);
    } else if dashes < max {
        stage.set_dashes(max);
    }
    stage.act(Action::RefillStamina);
    let feet = stage.feet();
    let side = match sign(feet.x - at.x) {
        0 => -1,
        side => side,
    };
    let her = stage.add(0, at, Part::Double(Double::new(facing(side))));
    stage.face(facing(-side));
    let aside = side as f32 * 4.0;
    stage
        .over(0.2, |progress| {
            stage.pull_player(lerp_point(feet, shifted(at, aside, -3.0), progress));
            stage.place(her, lerp_point(at, shifted(at, -aside, 3.0), progress));
        })
        .await;
    if arrives {
        let (feet, camera) = (stage.feet(), stage.camera());
        let focus = point(
            (feet.x - camera.x).clamp(120.0, 200.0),
            (feet.y - camera.y).clamp(60.0, 120.0),
        );
        let zooming = stage.clone();
        stage.spawn(id, async move { zooming.zoom_to(focus, 1.5, 0.18).await });
        stage.get().time_rate = 0.5;
    } else {
        stage.sound("event:/char/badeline/booster_throw", at);
    }
    stage.double(her, |her| her.moves.play("boost"));
    stage.wait(0.1).await;
    {
        let stage = &mut *stage.get();
        if let Some(player) = &mut stage.puppet {
            player.actor.move_by(&stage.world, Axis::Y, 5.0);
        }
    }
    stage.wait(0.1).await;
    if completes {
        stage.act(Action::StopTimer);
        stage.act(Action::RegisterCompletion);
    }
    let hold = |on: bool| {
        stage.puppet(|player| player.active = on);
        stage.entity(her, |entity| entity.active = on);
    };
    if arrives && is_last {
        begin_last_launch(&stage, id, has_words);
        hold(false);
        stage.entity(id, |entity| entity.active = false);
        frame().await;
        hold(true);
    }
    stage.alarm(id, 0.15, move |stage| {
        let (dashes, max) = stage.get().dash_counts();
        if dashes < max {
            stage.set_dashes(dashes + 1);
        }
        stage.remove(her);
        stage.ripple(stage.at(her), 0.25);
    });
    stage.shake(0.3);
    stage.boost(id, |boost| boost.holds = false);
    if arrives {
        nested_launch(&stage, id, at, is_last, completes).await;
    } else {
        stage.release();
        stage.act(Action::BadelineLaunch { at_x: at.x });
        stage.send_orb_on(id);
        stage.shake_up(0.3);
        stage.ripple(at, 0.4);
    }
}

/// The orb's last throw.
async fn nested_launch(stage: &Shared, id: Id, at: Point, is_last: bool, completes: bool) {
    if is_last {
        let event = "event:/new_content/char/badeline/booster_finalfinal_part2";
        stage.start_sound(Voice::LastBoost, event, at);
    }
    stage.act(Action::Effect(Effect::Freeze(0.1)));
    frame().await;
    if completes {
        stage.act(Action::HideTimer);
    }
    stage.flash(0.5, true);
    stage.shake_up(0.6);
    stage.act(Action::Burst {
        at,
        seconds: 0.6,
        radius: (8.0, 64.0),
        strength: 0.5,
    });
    stage.reset_zoom();
    stage.release();
    stage.act(Action::SummitLaunch { at_x: at.x });
    stage.get().time_rate = 1.0;
    stage.puff(at);
    stage.act(Action::UnlockCamera);
    stage.act(Action::OffsetCamera(point(0.0, -16.0)));
    stage.remove(id);
}

fn begin_last_launch(stage: &Shared, orb: Id, has_words: bool) {
    let on_start = |stage: &Shared| {
        stage.act(Action::PlayMusic(None));
        let mut stage = stage.get();
        stage.wipes_white = true;
        stage.has_golden = stage.input.has_golden;
        stage.launch = Some(Launch::default());
    };
    let script = move |stage, id| launch_last(stage, id, orb, has_words);
    stage.begin_scene(Cutscene::LastLaunch, BEHIND_ALL, on_start, script);
}

impl Shared {
    fn launch<T>(&self, change: impl FnOnce(&mut Launch) -> T) -> T {
        change(self.get().launch.get_or_insert_default())
    }
}

async fn launch_last(stage: Shared, id: Id, orb: Id, has_words: bool) {
    stage.get().time_rate = 1.0;
    stage.entity(orb, |entity| entity.active = false);
    frame().await;
    if has_words {
        stage.say(Line::LastBoost, &[]).await;
    } else {
        stage.wait(0.152).await;
    }
    stage.launch(|launch| launch.offset.y = -20.0);
    stage.entity(orb, |entity| entity.active = true);
    stage.get().ignores_bounds = true;
    frame().await;
    stage.act(Action::LaunchBlackHole);
    let waving = stage.clone();
    stage.spawn(id, async move {
        let mut time: f32 = 0.0;
        loop {
            let y = (time * 0.5).sin() * 16.0 + (time * 0.25).sin() * 8.0;
            waving.launch(|launch| launch.wave = point(time.sin() * 16.0, y));
            time += waving.delta() * 2.0;
            frame().await;
        }
    });
    let bird = stage.spawn(id, pass_by(stage.clone()));
    stage.launch(|launch| launch.has_streaks = true);
    stage
        .over(12.0, |progress| {
            stage.launch(|launch| launch.white = progress);
            stage.act(Action::FadeBlackHoleFront(1.0 - progress));
        })
        .await;
    stage.ended(Some(bird)).await;
    stage.start_wipe(4.0, true);
    if !stage.get().has_golden {
        stage.act(Action::PlayMusic(Some(GRANNY_MUSIC)));
    }
    let from = stage.launch(|launch| launch.offset.y);
    stage
        .over(2.0, |progress| {
            let y = lerp(from, 180.0, big_back_in(progress));
            stage.launch(|launch| launch.offset.y = y);
        })
        .await;
    stage.wiped().await;
    stage.end_scene(false);
}

/// The bird rises beside the player, rolls round them and is off.
async fn pass_by(stage: Shared) {
    stage.wait(0.8).await;
    let bird = stage.bring_bird(Point::default(), &BIRD_GLIDE_UP, -1.0);
    let step = |at: Point| stage.launch(|launch| launch.bird = at);
    let (from, to) = (point(200.0, 220.0), point(128.0, 66.0));
    stage
        .over(4.0, |progress| {
            step(lerp_point(from, to, back_out(progress)))
        })
        .await;
    stage.play(bird, &BIRD_ROLL);
    stage
        .over(2.0, |progress| {
            step(shifted(to, 64.0 * cube_in_out(progress), 0.0));
        })
        .await;
    let from = stage.launch(|launch| launch.bird);
    let to = point(120.0, -100.0);
    let mut rolled = false;
    stage
        .over(4.0, |progress| {
            if progress >= 0.35 && !rolled {
                stage.play(bird, &BIRD_ROLL);
                rolled = true;
            }
            let at = lerp_point(from, to, big_back_in(progress));
            step(shifted(at, progress * 32.0, 0.0));
        })
        .await;
    stage.drop_bird();
}

fn end_last_launch(stage: &Shared, skipped: bool) {
    if skipped {
        stage.act(Action::StopSound(Voice::LastBoost));
    }
    stage.puppet(|player| player.speed = Vec2::ZERO);
    stage.release();
    let has_golden = {
        let mut stage = stage.get();
        stage.ignores_bounds = false;
        stage.time_rate = 1.0;
        stage.has_golden
    };
    if has_golden {
        stage.teleport(GOLDEN_ROOM, Arrival::Launched);
    } else {
        stage.teleport(GRANNY_ROOM, Arrival::Carried);
    }
}

// Granny

fn begin_farewell(stage: &Shared) {
    stage.act(Action::StopTimer);
    stage.act(Action::HideTimer);
    stage.act(Action::DisableSaveQuit);
    stage.act(Action::SetColorGrade("none"));
    stage.set_snapshot(Snapshot::GrannyClouds, true);
}

async fn meet_granny(stage: Shared, id: Id) {
    stage.set_dashes(1);
    stage.puppet(|player| {
        player.play("idle");
        player.visible = false;
    });
    stage.act(Action::PlayMusic(Some(GRANNY_MUSIC)));
    stage.start_wipe(2.0, false);
    stage.get().wipes_white = true;
    stage.wait(2.0).await;
    stage.wait(1.5).await;
    let zooming = stage.clone();
    stage.spawn(id, async move {
        zooming.zoom_to(point(160.0, 125.0), 2.0, 5.0).await;
    });
    stage.wait(0.2).await;
    let event = "event:/new_content/char/madeline/screenentry_gran";
    stage.sound(event, Point::default());
    stage.wait(0.3).await;
    let bottom = stage.get().bottom();
    stage.puppet(|player| {
        let x = player.position().x;
        player.place(point(x, (bottom + 8) as f32));
        player.speed.y = -160.0;
        player.visible = true;
        player.falls = false;
    });
    while !stage.on_ground() || stage.body().speed.y < 0.0 {
        let before = stage.body().speed.y;
        // Mono rounds the entire addition once, when storing Speed.Y.
        let gravity = f64::from(stage.delta()) * 900.0 * f64::from(0.2f32);
        let speed = (f64::from(before) + gravity) as f32;
        let peaks = before < 0.0 && speed >= 0.0;
        stage.puppet(|player| player.speed.y = if peaks { 0.0 } else { speed });
        if peaks {
            stage.wait(0.2).await;
        }
        frame().await;
    }
    let feet = stage.feet();
    let event = "event:/new_content/char/madeline/screenentry_gran_landing";
    stage.sound(event, feet);
    let sprite = Sprite::new(&GRANNY_IDLE);
    let granny = stage.add(1000, shifted(feet, 164.0, 0.0), Part::Granny(sprite, None));
    stage.get().granny = Some(granny);
    let walk = walk_granny(stage.clone(), granny, shifted(feet, 32.0, 0.0));
    let walk = stage.spawn(id, walk);
    stage.get().task = Some(walk);
    stage.wait(2.0).await;
    stage.face(Facing::Left);
    stage.wait(1.6).await;
    stage.face(Facing::Right);
    stage.wait(0.8).await;
    stage.walk_by(4, false, 0.4).await;
    stage.wait(0.8).await;
    let cues = &[
        Cue::GrannyLaughs,
        Cue::GrannyStops,
        Cue::StepToGranny,
        Cue::GrannyGoes,
        Cue::FadeToWhite,
        Cue::AwaitGranny,
    ];
    stage.say(Line::Farewell, cues).await;
    stage.wait(2.0).await;
    while stage.get().veil.opacity < 1.0 {
        frame().await;
    }
    stage.end_scene(false);
}

async fn walk_granny(stage: Shared, granny: Id, target: Point) {
    stage.sprite(granny, |sprite| sprite.scale.0 = -1.0);
    stage.play(granny, &GRANNY_WALK);
    let mut speed = 0.0;
    while stage.at(granny) != target {
        let delta = stage.delta();
        speed = approach(speed, 15.0, 160.0 * delta);
        stage.place(
            granny,
            approach_point(stage.at(granny), target, speed * delta),
        );
        frame().await;
    }
    stage.play(granny, &GRANNY_IDLE);
    frame().await;
}

impl Shared {
    fn granny(&self) -> Id {
        let granny = self.get().granny;
        granny.expect("Granny is in the scene")
    }
}

async fn granny_goes(stage: &Shared) {
    stage.act(Action::SetMusicParameter("end", 1.0));
    let (walking, x) = (stage.clone(), stage.feet().x as i32 + 8);
    stage.spawn(stage.scene_id(), async move {
        walking.walk_to_exactly(x, false, 0.4).await;
    });
    stage.wait(0.1).await;
    let granny = stage.granny();
    let at = stage.at(granny);
    let event = "event:/new_content/char/granny/dissipate";
    stage.start_sound(Voice::Dissipate, event, at);
    let Some(Look::Granny { image, mirrored }) = stage.get().entities[&granny].look() else {
        unreachable!()
    };
    stage.act(Action::Disperse { image, at, mirrored });
    frame().await;
    stage.entity(granny, |granny| granny.visible = false);
    stage.wait(3.5).await;
}

fn fade_to_white(stage: &Shared) {
    let scene = stage.scene_id();
    let fading = stage.clone();
    stage.spawn(scene, async move {
        let zooming = fading.clone();
        fading.spawn(scene, async move { zooming.zoom_back(8.0).await });
        fading.get().veil.white = true;
        while fading.get().veil.opacity < 1.0 {
            let step = fading.delta() / 8.0;
            let mut stage = fading.get();
            stage.veil.opacity = approach(stage.veil.opacity, 1.0, step);
            drop(stage);
            frame().await;
        }
    });
}

fn end_farewell(stage: &Shared, skipped: bool) {
    stage.set_snapshot(Snapshot::GrannyClouds, false);
    if skipped {
        stage.act(Action::StopSound(Voice::Dissipate));
    }
    stage.act(Action::EarnFarewell);
    stage.teleport(ENDING_ROOM, Arrival::Carried);
}

/// Only Debug Mode leads to her in the map's unused corner.
async fn talk_in_debug_mode(stage: Shared, id: Id) {
    stage.puppet(|player| player.leads_camera = true);
    while !stage.on_ground() {
        frame().await;
    }
    let at = stage.at(id);
    nested(stage.walk_to_exactly(at.x as i32 - 16, false, 1.0)).await;
    stage.face(Facing::Right);
    stage.wait(0.5).await;
    let camera = stage.camera();
    let focus = point(at.x - camera.x, at.y - camera.y - 32.0);
    nested(stage.zoom_to(focus, 2.0, 0.5)).await;
    stage.say(Line::DebugMode, &[]).await;
    stage.entity(id, |entity| {
        if let Part::Granny(_, Some(talker)) = &mut entity.part {
            talker.disabled_for = Some(0.0);
        }
    });
    nested(stage.zoom_back(0.5)).await;
    stage.end_scene(false);
}

fn end_debug_talk(stage: &Shared, id: Id) {
    stage.release();
    stage.drop_scripts(id);
    stage.play(id, &GRANNY_IDLE);
}

// The ending

fn begin_ending(stage: &Shared) {
    stage.act(Action::PlayAmbience(None));
    // When the scene joins during an update, its input predates this request.
    // The level supplies the save's actual status on the next update.
    stage.get().input.is_saving = true;
    stage.act(Action::AutoSave);
    stage.act(Action::StopTimer);
    stage.act(Action::HideTimer);
    stage.act(Action::DisableSaveQuit);
    stage.act(Action::LockPause(true));
}

impl Shared {
    fn end<T>(&self, change: impl FnOnce(&mut EndScreen) -> T) -> T {
        change(self.get().end.get_or_insert_with(EndScreen::new))
    }

    fn zoom_end(&self, id: Id, from: f32, to: f32, seconds: f32, ease: fn(f32) -> f32) {
        let stage = self.clone();
        self.spawn(id, async move {
            stage.end(|end| end.zoom = from);
            let step = |progress| {
                let zoom = lerp(from, to, ease(progress));
                stage.end(|end| {
                    end.zoom = zoom;
                    end.picture.scale = (zoom, zoom);
                });
            };
            stage.over(seconds, step).await;
            stage.end(|end| end.zoom = to);
        });
    }

    fn fade_end(&self, id: Id, from: f32, to: f32, seconds: f32, delay: f32) {
        let stage = self.clone();
        self.spawn(id, async move {
            stage.fade_end_by(from, to, seconds, delay).await
        });
    }

    async fn fade_end_by(&self, from: f32, to: f32, seconds: f32, delay: f32) {
        let shade = |opacity| self.end(|end| end.shade.opacity = opacity);
        shade(from);
        self.wait(delay).await;
        let step = |progress| shade(lerp(from, to, progress));
        self.over(seconds, step).await;
        shade(to);
    }

    async fn play_end(&self, frames: &[usize]) {
        for &image in frames {
            self.end(|end| end.frame = Some(image));
            self.wait(END_FRAME_SECONDS).await;
        }
    }

    /// Goes on without end if `seconds` is infinite.
    async fn loop_end(&self, frames: &[usize], seconds: f32) {
        let mut time = 0.0;
        while time < seconds {
            let image = frames[(time / END_FRAME_SECONDS) as usize % frames.len()];
            self.end(|end| end.frame = Some(image));
            time += self.delta();
            frame().await;
        }
    }
}

const END_FRAME_SECONDS: f32 = 1.0 / 12.0;

/// Each image with how many times in a row it shows.
fn end_frames(runs: &[(usize, usize)]) -> Vec<usize> {
    let frames = runs
        .iter()
        .flat_map(|&(image, times)| std::iter::repeat_n(image, times));
    frames.collect()
}

fn linear(t: f32) -> f32 {
    t
}

async fn play_ending(stage: Shared, id: Id) {
    stage.get().wipe = None;
    stage.act(Action::CancelWipe);
    while stage.get().input.is_saving {
        frame().await;
    }
    stage.wait(1.0).await;
    stage.end(|end| end.frame = Some(0));
    stage.act(Action::LockPause(false));
    stage.wait(2.0).await;
    let event = "event:/new_content/music/lvl10/cinematic/end_intro";
    stage.start_sound(Voice::EndingIntro, event, Point::default());
    stage.act(Action::PlayAmbience(None));
    stage.fade_end(id, 1.0, 0.0, 4.0, 0.0);
    stage.zoom_end(id, 1.38, 1.2, 4.0, linear);
    nested(stage.loop_end(&[0], 2.0)).await;
    let blink = end_frames(&[(0, 1), (1, 2), (0, 2), (1, 2), (0, 8)]);
    nested(stage.loop_end(&blink, 2.0)).await;
    stage.act(Action::PlayMusic(Some(ENDING_MUSIC)));
    let event = "event:/new_content/env/10_endscene";
    stage.start_sound(Voice::EndingAmbience, event, Point::default());
    stage.zoom_end(id, 1.2, 1.05, 0.06, cube_out);
    nested(stage.play_end(&[2, 3, 4, 5, 6, 7])).await;
    nested(stage.loop_end(&[7], 1.5)).await;
    nested(stage.play_end(&end_frames(&[(8, 1), (9, 1), (10, 21)]))).await;
    let call = end_frames(&[
        (10, 1),
        (11, 1),
        (12, 1),
        (13, 17),
        (14, 29),
        (15, 1),
        (16, 1),
        (17, 1),
        (14, 24),
    ]);
    let seconds = (call.len() + 3) as f32 * END_FRAME_SECONDS;
    stage.end(|end| end.shade.white = false);
    stage.zoom_end(id, 1.05, 1.0, seconds, linear);
    stage.fade_end(id, 0.0, 1.0, seconds * 0.1, seconds * 0.85);
    stage.alarm(id, seconds, |stage| {
        let event = "event:/new_content/game/10_farewell/endscene_dial_theo";
        stage.sound(event, Point::default());
    });
    nested(stage.play_end(&call)).await;
    stage.end(|end| {
        end.frame = Some(18);
        end.shade.opacity = 1.0;
    });
    stage.wait(0.5).await;
    nested(stage.fade_end_by(1.0, 0.0, 1.2, 0.0)).await;
    let talking = stage.clone();
    let talk = stage.spawn(id, async move {
        let blink = end_frames(&[(18, 24), (19, 2), (18, 6), (20, 2)]);
        talking.loop_end(&blink, f32::INFINITY).await;
    });
    stage.get().task = Some(talk);
    stage.wait(1.0).await;
    stage.say(Line::Ending, &[Cue::ShowPicture]).await;
    stage.act(Action::SetMusicParameter("end", 1.0));
    let event = "event:/new_content/game/10_farewell/endscene_photo_zoom";
    stage.sound(event, Point::default());
    stage
        .over(4.0, |progress| {
            stage.act(Action::SetSoundParameter {
                voice: Voice::EndingAmbience,
                name: "fade",
                value: 1.0 - progress,
            });
            let scale = lerp(PICTURE_SCALE, 1.0, progress);
            stage.end(|end| {
                end.computer_dark = progress;
                end.picture.scale = (scale, scale);
            });
        })
        .await;
    stage.end_scene(false);
}

/// Theo's picture pops up on the screen, and Madeline opens it.
async fn show_picture(stage: &Shared) {
    let id = stage.scene_id();
    let sound = |event| stage.sound(event, Point::default());
    stage.end(|end| end.center = point(1230.0, 312.0));
    stage.fade_end(id, 0.0, 1.0, 0.25, 0.0);
    stage.zoom_end(id, 1.0, 1.1, 0.25, linear);
    stage.wait(0.25).await;
    let talk = stage.get().task.take();
    if let Some(talk) = talk {
        stage.stop(talk);
    }
    frame().await;
    stage.end(|end| {
        end.frame = Some(21);
        end.cursor.visible = true;
        end.center = SCREEN_CENTER;
    });
    stage.fade_end(id, 1.0, 0.0, 0.25, 0.0);
    stage.zoom_end(id, 1.1, 1.0, 0.25, linear);
    stage.wait(0.25).await;
    sound("event:/new_content/game/10_farewell/endscene_attachment_notify");
    let pop = |progress: f32| {
        let eased = big_back_out(progress);
        (1.5 - 0.5 * eased, 0.25 + 0.75 * eased)
    };
    stage.end(|end| {
        end.window = Layer {
            visible: true,
            position: SCREEN_CENTER,
            origin: SCREEN_CENTER,
            ..Layer::default()
        }
    });
    let step = |progress| stage.end(|end| end.window.scale = pop(progress));
    stage.over(0.3, step).await;
    stage.wait(0.25).await;
    let corner = point(1208.0, 620.0);
    stage.end(|end| {
        end.button = Layer {
            visible: true,
            position: corner,
            origin: corner,
            ..Layer::default()
        }
    });
    let step = |progress| stage.end(|end| end.button.scale = pop(progress));
    stage.over(0.25, step).await;
    stage.wait(0.8).await;
    let move_cursor = async |to: Point| {
        let from = stage.end(|end| end.cursor.position);
        let step = |progress| {
            let at = lerp_point(from, to, cube_in_out(progress));
            stage.end(|end| end.cursor.position = at);
        };
        stage.over(0.5, step).await;
    };
    move_cursor(point(-160.0, -190.0)).await;
    stage.wait(0.2).await;
    sound("event:/new_content/game/10_farewell/endscene_attachment_click");
    let step = |progress| {
        let scale = 1.0 - big_back_in(progress);
        stage.end(|end| end.button.scale = (scale, scale));
    };
    stage.over(0.25, step).await;
    stage.end(|end| end.button.visible = false);
    stage.wait(0.1).await;
    stage.end(|end| {
        end.picture.visible = true;
        end.picture.origin = SCREEN_CENTER;
    });
    let step = |progress| {
        let eased = big_back_out(progress);
        let scale = (
            (1.1 - 0.1 * eased) * PICTURE_SCALE,
            (0.9 + 0.1 * eased) * PICTURE_SCALE,
        );
        let below = 120.0 * (1.0 - cube_out(progress));
        stage.end(|end| {
            end.picture.scale = scale;
            end.picture.position = shifted(SCREEN_CENTER, 0.0, below);
            end.picture.opacity = progress;
        });
    };
    stage.over(0.4, step).await;
    stage.end(|end| {
        end.picture.position = SCREEN_CENTER;
        end.window.visible = false;
    });
    move_cursor(point(120.0, 30.0)).await;
    stage.end(|end| end.cursor.visible = false);
    stage.wait(2.0).await;
}

fn end_ending(stage: &Shared, id: Id) {
    stage.get().wipes_white = false;
    // Whoever skips early has not heard it start.
    stage.act(Action::PlayMusicInSilence(ENDING_MUSIC));
    stage.act(Action::SetMusicParameter("end", 1.0));
    stage.end(|end| {
        end.frame = Some(21);
        end.zoom = 1.0;
        end.shade = Shade::default();
        end.center = SCREEN_CENTER;
        end.picture.scale = (1.0, 1.0);
        end.picture.visible = true;
        end.picture.position = SCREEN_CENTER;
        end.picture.origin = SCREEN_CENTER;
        end.computer_dark = 1.0;
        end.window.visible = false;
        end.cursor.visible = false;
        end.button.visible = false;
    });
    stage.act(Action::StopSound(Voice::EndingIntro));
    stage.act(Action::StopSound(Voice::EndingAmbience));
    stage.drop_scripts(id);
    stage.act(Action::LockPause(true));
    stage.act(Action::HideTimer);
    stage.spawn(id, leave_chapter(stage.clone(), id));
}

/// Waits for the player to look their fill.
async fn leave_chapter(stage: Shared, id: Id) {
    stage.get().cutscene = Some(Cutscene::Ending);
    stage.wait(0.5).await;
    stage.end(|end| end.shows_clock = true);
    while !stage.get().input.confirm {
        frame().await;
    }
    let event = "event:/new_content/game/10_farewell/endscene_final_input";
    stage.sound(event, Point::default());
    stage.end(|end| end.shows_clock = false);
    stage.zoom_end(id, 1.0, 0.75, 5.0, cube_in);
    stage.fade_end(id, 0.0, 1.0, 5.0, 0.0);
    stage.wait(4.0).await;
    let fade = |progress| stage.act(Action::SetMusicParameter("fade", 1.0 - progress));
    stage.over(3.0, fade).await;
    stage.act(Action::PlayMusic(None));
    stage.wait(1.0).await;
    stage.end(|end| end.frame = None);
    stage.act(Action::CompleteArea);
}

// ---------------------------------------------------------------------------
// Cues
// ---------------------------------------------------------------------------

/// What a `{trigger}` in the text sets off.
#[derive(Clone, Copy)]
enum Cue {
    HeartStep,
    StepToGrave,
    GraveBadeline,
    SitAtGrave,
    BadelineTurns,
    BadelineLeavesMoon,
    StandUpAndTurn,
    StepLeft,
    StepRight,
    FlickerSky,
    OpenSky,
    BirdIsHurt,
    BirdGetsUp,
    GoToBird,
    GoToBirdAgain,
    BadelineAtCrash,
    StepBack,
    SitDown,
    Hug,
    StandUp,
    LookToBird,
    TurnAway,
    TurnBack,
    StepForward,
    GrannyLaughs,
    GrannyStops,
    StepToGranny,
    GrannyGoes,
    FadeToWhite,
    AwaitGranny,
    ShowPicture,
}

async fn run_cue(stage: Shared, cue: Cue) {
    let stage = &stage;
    let walk = async |x: f32| nested(stage.walk_to(stage.feet().x + x, false)).await;
    match cue {
        Cue::HeartStep => {
            stage.wait(0.1).await;
            let ahead = stage.body().hitbox.offset(12, 1);
            let grounded = stage.get().world.solid_at(ahead).is_some();
            if grounded {
                let x = stage.feet().x as i32 + 10;
                nested(stage.walk_to_exactly(x, false, 1.0)).await;
                stage.release();
            }
            stage.wait(0.2).await;
        }
        Cue::StepToGrave => walk(8.0).await,
        Cue::GraveBadeline => {
            stage.set_max_dashes(1);
            stage.set_dashes(1);
            let at = shifted(stage.feet(), -12.0, -10.0);
            stage.ripple(at, 0.5);
            let her = stage.bring_double(at, Facing::Right);
            stage.sound("event:/char/badeline/maddy_split", at);
            let (up, turns) = (shifted(at, 0.0, -6.0), Some(Facing::Right));
            nested(stage.float_to(her, up, false, turns, false)).await;
        }
        Cue::SitAtGrave => {
            stage.wait(0.2).await;
            stage.puppet(|player| player.act("sitDown"));
            stage.wait(0.3).await;
        }
        Cue::BadelineTurns => turn_badeline(stage).await,
        Cue::BadelineLeavesMoon => {
            stage.wait(0.5).await;
            stage.vanish();
            stage.wait(0.8).await;
            stage.face(Facing::Right);
            stage.wait(0.6).await;
        }
        Cue::StandUpAndTurn => stand_up_and_turn(stage).await,
        Cue::StepLeft => walk(-16.0).await,
        Cue::StepRight => walk(32.0).await,
        Cue::FlickerSky => flicker_sky(stage).await,
        Cue::OpenSky => open_sky(stage).await,
        Cue::BirdIsHurt => bird_is_hurt(stage).await,
        Cue::BirdGetsUp => bird_gets_up(stage).await,
        Cue::GoToBird => go_to_bird(stage).await,
        Cue::GoToBirdAgain => go_to_bird_again(stage).await,
        Cue::BadelineAtCrash => badeline_at_crash(stage).await,
        Cue::StepBack => {
            stage.walk_by(-4, true, 0.5).await;
            stage.wait(0.8).await;
        }
        Cue::SitDown => sit_down(stage).await,
        Cue::Hug => hug(stage).await,
        Cue::StandUp => stand_up(stage).await,
        Cue::LookToBird => look_to_bird(stage).await,
        Cue::TurnAway => {
            stage.act(Action::FadeColorGrade {
                grade: "feelingdown",
                speed: 0.1,
            });
            walk(-16.0).await;
        }
        Cue::TurnBack => {
            stage.face(Facing::Right);
            stage.wait(0.2).await;
        }
        Cue::StepForward => {
            let (walking, spawn) = (stage.clone(), stage.nearest_spawn());
            stage.spawn(stage.scene_id(), async move {
                walking.walk_to_exactly(spawn.x as i32, false, 1.0).await;
            });
            stage.wait(0.1).await;
            let her = stage.her();
            let aside = shifted(stage.at(her), 20.0, 0.0);
            nested(stage.float_to(her, aside, false, None, false)).await;
        }
        Cue::GrannyLaughs => stage.play(stage.granny(), &GRANNY_LAUGH),
        Cue::GrannyStops => stage.play(stage.granny(), &GRANNY_IDLE),
        Cue::StepToGranny => stage.walk_by(8, false, 0.4).await,
        Cue::GrannyGoes => granny_goes(stage).await,
        Cue::FadeToWhite => fade_to_white(stage),
        Cue::AwaitGranny => {
            let walk = stage.get().task;
            stage.ended(walk).await;
        }
        Cue::ShowPicture => show_picture(stage).await,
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
        stage.input.confirm || stage.input.cancel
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
// A tick
// ---------------------------------------------------------------------------

impl Shared {
    /// Lets entities join and leave, and puts the rest in order.
    fn settle(&self) {
        let mut starts = Vec::new();
        {
            let stage = &mut *self.get();
            if stage.scene.is_none() {
                stage.veil = Shade::default();
                stage.launch = None;
            }
            for (&id, entity) in &mut stage.entities {
                if std::mem::take(&mut entity.is_new) {
                    starts.extend(entity.start.0.take());
                }
                let barrier = match &entity.part {
                    Part::Barrier(solid) if entity.is_leaving => *solid,
                    _ => None,
                };
                if let Some(solid) = barrier {
                    stage.world.remove(solid);
                }
                if entity.is_leaving && stage.boost == Some(id) {
                    stage.boost = None;
                }
            }
            stage.entities.retain(|_, entity| !entity.is_leaving);
            stage.order = stage.entities.keys().copied().collect();
            let entities = &stage.entities;
            stage
                .order
                .sort_by_key(|id| (-entities[id].depth, entities[id].order));
        }
        for start in starts {
            start(self);
        }
    }

    fn step(&self, id: Id, portraits: &mut dyn Portraits) {
        let is_active = |stage: &Shared| {
            let stage = stage.get();
            stage.entities.get(&id).is_some_and(|entity| entity.active)
        };
        if !is_active(self) {
            return;
        }
        if id == PLAYER {
            return self.step_player();
        }
        self.step_before_scripts(id);
        self.run_scripts(id);
        self.step_after_scripts(id, portraits);
    }

    /// What an entity does ahead of its own scripts.
    fn step_before_scripts(&self, id: Id) {
        let on_interval = self.on_interval(0.1);
        let mut skips_ahead = false;
        {
            let stage = &mut *self.get();
            let (delta, body) = (stage.delta, stage.body());
            let mood = stage.mood();
            let Some(entity) = stage.entities.get_mut(&id) else {
                return;
            };
            let at = entity.position;
            match &mut entity.part {
                Part::Double(her) => {
                    if her.update(mood, delta) {
                        stage.sound("event:/char/badeline/footstep", at);
                    }
                }
                // This one does not slow down with the rest.
                Part::Bird { sprite, .. } => sprite.update(DELTA, &mut stage.random),
                Part::Granny(sprite, _) | Part::HubBird(sprite) => {
                    sprite.update(delta, &mut stage.random);
                }
                Part::Fling(fling) => {
                    if let Some(barrier) = fling.barrier {
                        // The view waits for the player too.
                        let limit = stage.entities[&barrier].position.x - 336.0;
                        if stage.camera.x > limit {
                            stage.move_camera(point(limit, stage.camera.y));
                        }
                    }
                    let Some(Entity {
                        part: Part::Fling(fling),
                        ..
                    }) = stage.entities.get_mut(&id)
                    else {
                        return;
                    };
                    fling.sprite.update(delta, &mut stage.random);
                    if fling.sheds && on_interval {
                        stage.actions.push(Action::Particles {
                            kind: Particle::FlingFeather,
                            count: 1,
                            at: shifted(at, 0.0, -8.0),
                            spread: point(6.0, 4.0),
                        });
                    }
                }
                Part::Barrier(solid) if solid.is_none() => {
                    let area = Rect::new(at.x as i32, at.y as i32, 8, 400);
                    if area.overlaps(body.hitbox) {
                        entity.active = false;
                    } else {
                        *solid = Some(stage.world.add_solid(area));
                    }
                }
                Part::Boost(boost) => {
                    let glows = boost.shows_orb
                        && calc::scene_interval(stage.input.clock, delta, 0.05);
                    if glows {
                        stage.actions.push(Action::Particles {
                            kind: Particle::BoostGlow,
                            count: 1,
                            at,
                            spread: point(3.0, 3.0),
                        });
                    }
                    if let Some(player) = &mut stage.puppet
                        && boost.holds
                    {
                        player.speed = Vec2::ZERO;
                    }
                    if !boost.travels {
                        let away = distance(at, body.center());
                        let reach =
                            12.0 * (1.0 - part(away, 16.0, 64.0)) / away.max(f32::MIN_POSITIVE);
                        let lean = point(
                            (body.center().x - at.x) * reach,
                            (body.center().y - at.y) * reach,
                        );
                        boost.lean = approach_point(boost.lean, lean, 32.0 * delta);
                        skips_ahead = boost.can_skip
                            && body.position.x - at.x >= 100.0
                            && boost.node + 1 < boost.nodes.len();
                    }
                    boost.sprite.update(delta, &mut stage.random);
                }
                _ => {}
            }
            stage.hear_sprite(id);
        }
        if skips_ahead {
            self.boost(id, |boost| {
                boost.travels = true;
                boost.node += 1;
                boost.collides = false;
            });
            self.send_orb_on(id);
            self.ripple(self.at(id), 0.4);
        }
    }

    fn step_after_scripts(&self, id: Id, portraits: &mut dyn Portraits) {
        let mut listener = None;
        let mut speech = None;
        {
            let stage = &mut *self.get();
            let (delta, body) = (stage.delta, stage.body());
            let (talk, on_ground) = (stage.input.talk, stage.body_on_ground());
            let is_launch = matches!(stage.scene, Some((Cutscene::LastLaunch, it)) if it == id);
            if is_launch {
                stage.fly_launch();
            }
            let Some(entity) = stage.entities.get_mut(&id) else {
                return;
            };
            let at = entity.position;
            match &mut entity.part {
                Part::Grave(talker) | Part::Granny(_, Some(talker)) => {
                    if talker.update(at, body, on_ground, talk, delta) {
                        listener = Some(at);
                    }
                }
                Part::Fling(fling) if fling.started => {
                    stage.actions.push(Action::MoveSound {
                        voice: Voice::Crash,
                        at,
                    });
                }
                Part::Speech(_) => {
                    speech = Some(std::mem::replace(&mut entity.part, Part::Stagehand));
                }
                _ => {}
            }
        }
        if let Some(at) = listener {
            self.start_talk(id, at);
        }
        if let Some(Part::Speech(mut speech)) = speech {
            let delta = self.delta();
            let mut talk = Talk {
                stage: self,
                cues: speech.cues,
                running: &mut speech.cue,
                portraits,
            };
            speech.textbox.update(DELTA, delta, &mut talk);
            self.entity(id, |entity| {
                entity.is_leaving |= !speech.textbox.is_open();
                entity.part = Part::Speech(speech);
            });
        }
    }

    fn start_talk(&self, id: Id, at: Point) {
        let delta = self.delta();
        let mut is_grave = false;
        self.entity(id, |entity| {
            if let Part::Grave(talker) = &mut entity.part {
                // OnTalk runs before this turn's disable timer advances.
                talker.disabled_for = Some(delta);
                is_grave = true;
            }
        });
        if is_grave {
            self.set_flag(GRAVE_FLAG, true);
            let orb = self.get().grave_orb;
            self.begin_scene(
                Cutscene::Grave,
                0,
                |_| (),
                move |stage, _| visit_grave(stage, at, orb),
            );
        } else {
            self.enter_scene(Cutscene::DebugMode, id);
            self.spawn(id, talk_in_debug_mode(self.clone(), id));
        }
    }

    fn step_player(&self) {
        let on_ground = {
            let stage = self.get();
            stage.body().speed.y >= 0.0 && stage.body_on_ground()
        };
        let steers = {
            let stage = &mut *self.get();
            let slow = stage.body().speed.y.abs() < 40.0 && stage.input.jump_held;
            let gravity = if slow { 0.5 } else { 1.0 } * if stage.space { 0.6 } else { 1.0 };
            let delta = stage.delta;
            match &mut stage.puppet {
                Some(player) if player.active => {
                    let seconds = if stage.space { delta * 0.5 } else { delta };
                    stage.actions.push(Action::AdvancePlayerSprite(seconds));
                    player.on_ground = on_ground;
                    if player.state == State::Dummy {
                        player.steer(gravity, delta);
                    }
                    true
                }
                _ => false,
            }
        };
        if steers {
            // The ground gives the dashes back, whoever moves the player.
            let (dashes, max) = self.get().dash_counts();
            if on_ground && dashes < max {
                self.set_dashes(max);
            }
            self.run_scripts(PLAYER);
            let stage = &mut *self.get();
            if let Some(player) = &mut stage.puppet {
                let is_in_one_way = |rect| stage.world.one_ways_at(rect).next().is_some();
                if !on_ground && player.speed.y <= 0.0 && is_in_one_way(player.actor.rect) {
                    // One-way platforms help them up.
                    let rise = -40.0 * stage.delta;
                    player.actor.move_by(&stage.world, Axis::Y, rise);
                }
                player.go(&stage.world, stage.delta);
                if player.leads_camera {
                    stage.follow();
                }
            }
        } else if self.get().puppet.is_some() {
            return;
        }
        self.touch();
    }

    /// The player touches the orb or the bird that waits. Of the orb, a free
    /// player's step may have told already.
    fn touch(&self) {
        let orb;
        let mut bird = None;
        {
            let stage = &mut *self.get();
            let hurtbox = stage.body().hurtbox;
            let asked = stage.met.take();
            orb = asked.unwrap_or_else(|| stage.orb_met_by(hurtbox));
            for (&id, entity) in stage.entities.iter().filter(|(_, it)| !it.is_new) {
                if let Part::Fling(it) = &entity.part
                    && !it.started
                    && touches(shifted(entity.position, 0.0, -8.0), 16.0, hurtbox)
                {
                    bird = Some(id);
                }
            }
        }
        if let Some(id) = orb {
            self.spawn(id, throw_up(self.clone(), id));
        }
        if let Some(id) = bird {
            self.take_off(id);
        }
    }

    fn take_off(&self, id: Id) {
        let (mut flight, mut barrier, mut crashes) = (None, None, false);
        self.fling(id, |fling| {
            fling.started = true;
            flight = fling.flight.take();
            barrier = fling.barrier.take();
            crashes = fling.crashes;
            fling.sprite.scale.0 = 1.0;
        });
        if let Some(flight) = flight {
            self.stop(flight);
        }
        self.puppet(|player| player.speed = Vec2::ZERO);
        self.release();
        self.set_depth(id, -5);
        self.play(id, &BIRD_STRUGGLE);
        if let Some(barrier) = barrier {
            self.remove(barrier);
        }
        if crashes {
            self.act(Action::StopCassetteBlocks);
            self.begin_scene(
                Cutscene::CatchBird,
                0,
                |_| (),
                move |stage, _| catch_bird(stage, id),
            );
        } else {
            self.begin_scene(
                Cutscene::MissBird,
                0,
                |_| (),
                move |stage, scene| miss_bird(stage, scene, id),
            );
        }
    }
}

impl Stage {
    fn line(&self, line: Line) -> Text {
        self.texts.as_ref().expect("only Farewell actors speak").lines[line as usize].clone()
    }

    /// The textbox in the room, from when it joins until it goes.
    fn speech(&self) -> Option<&Speech> {
        let entities = self.order.iter().filter_map(|id| self.entities.get(id));
        let mut parts = entities.map(|entity| &entity.part);
        parts.find_map(|part| match part {
            Part::Speech(speech) => Some(&**speech),
            _ => None,
        })
    }

    fn mood(&self) -> Option<&'static str> {
        mood(self.speech()?.textbox.portrait()?)
    }

    /// Sways the view and the bird beside the player.
    fn fly_launch(&mut self) {
        let camera = self.camera;
        let Some(launch) = &mut self.launch else {
            return;
        };
        launch.timer += self.delta;
        let (time, at) = (launch.timer, launch.bird);
        let look = shifted(launch.offset, launch.wave.x, launch.wave.y);
        self.actions.push(Action::OffsetCamera(look));
        if let Some(bird) = self.bird.and_then(|id| self.entities.get_mut(&id)) {
            let sway = (time * 0.1).sin() * 4.0 + (time * 0.25).sin() * 4.0;
            bird.position = shifted(camera, at.x + time.sin() * 4.0, at.y + sway);
        }
    }
}

impl Wipe {
    /// Returns true once it is through and gone.
    fn update(&mut self) -> bool {
        if std::mem::take(&mut self.is_new) {
            return false;
        }
        if self.percent < 1.0 {
            self.percent = approach(self.percent, 1.0, DELTA / self.seconds);
            return false;
        }
        std::mem::replace(&mut self.is_through, true)
    }

    fn opacity(&self) -> f32 {
        if self.closes {
            cube_out(self.percent)
        } else {
            1.0 - cube_in(self.percent)
        }
    }
}

// ---------------------------------------------------------------------------
// The story of a room
// ---------------------------------------------------------------------------

pub struct Farewell {
    heart_text: Option<Id>,
    stage: Shared,
    skip: Option<Script>,
    /// The entities joined as the room loaded, and the next tick lets none join.
    is_settled: bool,
    /// The player stops once that next tick is over.
    stops_player: bool,
}

/// Its scripts hold the stage that holds them.
impl Drop for Farewell {
    fn drop(&mut self) {
        let entities = std::mem::take(&mut self.stage.get().entities);
        drop(entities);
    }
}

fn in_world(place: Point, room: &Room) -> Point {
    shifted(place, room.bounds.x as f32, room.bounds.y as f32)
}

impl Farewell {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        let stage = &mut *self.stage.get();
        for (id, entity) in &mut stage.entities {
            tour.with_id("farewell", *id as usize, &mut entity.position);
        }
    }

    /// A copy with a stage of its own. Scripts do not come along: see
    /// [`crate::runtime::copy_whole`].
    pub(crate) fn copy(&self) -> Farewell {
        Farewell {
            heart_text: self.heart_text.clone(),
            stage: self.stage.copy(),
            skip: self.skip.clone(),
            is_settled: self.is_settled.clone(),
            stops_player: self.stops_player.clone(),
        }
    }

    /// Sets up a room. `player` is as they come into it, already in their
    /// place.
    pub fn load(
        room: &Room,
        save: &SaveData,
        texts: Rc<Texts>,
        arrival: Arrival,
        player: &Player,
    ) -> Farewell {
        Self::load_actors(room, save, Some(texts), arrival, player, &room.entities)
    }

    /// The Core has its own story, but its terminal orbs run the same throw.
    /// Give that routine only the orb, never the rest of the chapter's cast.
    pub(crate) fn core_launch(room: &Room, save: &SaveData, player: &Player) -> Option<Self> {
        let orb = room.entities.iter().find(|it| it.name == "badelineBoost" && it.nodes.is_empty())?;
        Some(Self::load_actors(room, save, None, Arrival::Transition, player, std::slice::from_ref(orb)))
    }

    fn load_actors(
        room: &Room,
        save: &SaveData,
        texts: Option<Rc<Texts>>,
        arrival: Arrival,
        player: &Player,
        actors: &[maps::Entity],
    ) -> Farewell {
        let session = save.session();
        let triggers = room.triggers.iter();
        let mut glitches = triggers.filter(|it| it.name == "moonGlitchBackgroundTrigger");
        let nodes = room.entities.iter().filter(|it| it.name == "cutsceneNode");
        let mut skip_nodes =
            nodes.filter(|it| it.attributes.text("nodeName").as_deref() == Some("player_skip"));
        let mut locks: Vec<_> = room
            .entities
            .iter()
            .filter(|it| it.name == "lockBlock")
            .map(|it| {
                (
                    it.id,
                    shifted(in_world(it.position, room), 16.0, 16.0),
                    true,
                )
            })
            .collect();
        locks.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
        let has_booster = room.entities.iter().any(|it| it.name == "booster");
        let shared = Shared(Rc::new(RefCell::new(Stage {
            texts,
            room: room.name.clone(),
            bounds: room.bounds,
            space: room.space,
            spawns: room.spawns.clone(),
            skip_node: skip_nodes.next().map(|it| in_world(it.position, room)),
            glitch: glitches.next().map(|it| {
                let length = match it.attributes.text("duration").as_deref() {
                    Some("Medium") => GlitchLength::Medium,
                    Some("Long") => GlitchLength::Long,
                    _ => GlitchLength::Short,
                };
                (
                    length,
                    it.attributes.bool("glitch").unwrap_or(true),
                    it.attributes.bool("stay").unwrap_or(false),
                )
            }),
            hub: Hub {
                bright: None,
                locks,
                booster: has_booster.then_some(true),
            },
            map_bird: None,
            music: session.audio.music.event().map(str::to_owned),
            input: Input::default(),
            camera: Point::default(),
            camera_floor: f32::INFINITY,
            delta: DELTA,
            time_rate: 1.0,
            world: World::default(),
            entities: BTreeMap::new(),
            order: Vec::new(),
            next_id: PLAYER + 1,
            running: HashSet::new(),
            look: Body::look(player, "idle"),
            puppet: None,
            dashes: player.dashes,
            max_dashes: player.inventory.dashes,
            ignores_bounds: false,
            scene: None,
            badeline: None,
            bird: None,
            boost: None,
            fling: None,
            granny: None,
            task: None,
            cutscene: None,
            zoom: Zoom::default(),
            wipe: None,
            // Every teleport leaves a white screen.
            wipes_white: arrival.is_teleport(),
            veil: Shade::default(),
            ascent: None,
            ascended: false,
            launch: None,
            end: None,
            snapshots: Vec::new(),
            has_golden: false,
            is_skipped: false,
            met: None,
            grave_orb: Point::default(),
            origin: Point::default(),
            moon_view: 0.0,
            perch: Point::default(),
            random: Random(0x9E37_79B9),
            solids: Vec::new(),
            birds: Vec::new(),
            placed_bird: None,
            actions: Vec::new(),
        })));

        // A teleport brings the player ahead of the room.
        let comes_first = matches!(arrival, Arrival::Carried | Arrival::Thrown);
        if comes_first {
            shared.add_player();
        }
        for entity in actors {
            shared.add_from_map(entity, room, save);
        }
        if !comes_first {
            shared.add_player();
        }
        shared.arrive(arrival);
        // The original adds them all as the room loads, and a room change shows
        // them for as long as the view moves over.
        let is_settled = arrival.is_teleport() || arrival == Arrival::Transition;
        if is_settled {
            shared.settle();
        }
        Farewell {
            stage: shared,
            heart_text: None,
            skip: None,
            is_settled,
            stops_player: arrival == Arrival::Thrown,
        }
    }

    /// What [`Farewell::load`] and [`Farewell::skip_cutscene`] ask for at once.
    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.stage.get().actions)
    }

    /// Starts what a trigger of the map asks for. Call it after this tick's
    /// [`Farewell::update`], or before the first tick for the triggers that go
    /// off as the room loads. `area` is the trigger's, in world pixels.
    /// `is_jumping_in` says that the player still flies into the chapter's
    /// first room, as they do only when it starts there. Returns None for
    /// events that are not this chapter's.
    pub fn begin(&mut self, event: Event, area: Rect, is_jumping_in: bool) -> Option<Vec<Action>> {
        let stage = &self.stage;
        match event {
            Event::GoToFuture => stage.act(Action::SwapRoom(FUTURE_ROOM)),
            Event::GoToPast => stage.act(Action::SwapRoom(PAST_ROOM)),
            Event::MoonIntro if is_jumping_in => {
                let view = stage.get().camera_target().x + 8.0;
                stage.get().moon_view = view;
                // They fly in, in front of everything.
                stage.set_depth(PLAYER, TOP);
                stage.begin_scene(Cutscene::Moon, NEAR, begin_moon, land_on_moon);
            }
            Event::MoonIntro => {
                let bird = stage.get().map_bird.take();
                if let Some((_, bird)) = bird {
                    stage.remove(bird);
                }
                stage.set_max_dashes(1);
                stage.set_dashes(1);
            }
            Event::HubIntro => {
                let spawn = stage.nearest_spawn();
                {
                    let stage = &mut *stage.get();
                    stage.origin = spawn;
                    for (_, _, shows) in &mut stage.hub.locks {
                        *shows = false;
                    }
                    if let Some(shows) = &mut stage.hub.booster {
                        *shows = false;
                    }
                }
                stage.begin_scene(
                    Cutscene::Hub,
                    0,
                    |_| (),
                    move |stage, id| show_hub(stage, id, spawn),
                );
            }
            Event::HubFadeToBright => stage.get().hub.bright = Some(area),
            Event::BadelineHelps => {
                let script = |stage, _| badeline_helps(stage);
                stage.begin_scene(Cutscene::BadelineHelps, NEAR, |_| (), script);
            }
            Event::FinalRoom { first } => {
                let script = move |stage, _| enter_last_room(stage, first);
                stage.begin_scene(Cutscene::LastRoom { first }, NEAR, |_| (), script);
            }
            Event::Farewell => {
                stage.begin_scene(Cutscene::Farewell, TOP, begin_farewell, meet_granny);
            }
            Event::FarewellEnd => {
                stage.puppet(|player| player.animates = false);
                stage.begin_scene(Cutscene::Ending, 0, begin_ending, play_ending);
                stage.end(|_| ());
            }
            Event::GoldenEnd => {
                stage.get().wipes_white = true;
                stage.start_wipe(1.0, true);
                if let Some(wipe) = &mut stage.get().wipe {
                    // This tick's `update` is over, and the wipe has yet to move.
                    wipe.is_new = false;
                    wipe.leads_to = Some(GRANNY_ROOM);
                }
            }
            Event::GoldenRoom => {
                stage.set_snapshot(Snapshot::GoldenRoom, true);
                stage.act(Action::SetColorGrade("golden"));
            }
            Event::FinalFlag => {
                let center = center(area);
                stage.sound("event:/new_content/game/10_farewell/pico8_flag", center);
                stage.act(Action::RaiseFinalFlag);
            }
            _ => return None,
        }
        if self.is_settled {
            // It came with the room, so it joins with the rest.
            stage.settle();
        }
        Some(self.take_actions())
    }

    /// The first half of a tick, up to the player.
    pub fn before_player(
        &mut self,
        input: Input,
        player: &Player,
        world: &mut World,
        portraits: &mut dyn Portraits,
    ) -> Vec<Action> {
        {
            let stage = &mut *self.stage.get();
            stage.input = input;
            stage.camera = input.camera;
            stage.delta = DELTA * stage.time_rate;
            // CS10_Ending advances the slide before its scripts can start or
            // stop it, including on the press that dismisses the photo.
            if let Some(end) = &mut stage.end {
                let target = if end.shows_clock { 1.0 } else { 0.0 };
                end.clock = approach(end.clock, target, stage.delta * 4.0);
            }
            stage.met = None;
            stage.look_at(player);
            // EventTrigger runs before the player, independently of the scene scripts.
            if self.skip.is_none()
                && let Some(area) = stage.hub.bright
            {
                let bright = part(stage.body().position.y, area.bottom() as f32, area.y as f32);
                stage.actions.push(Action::ShowBright(bright));
            }
            std::mem::swap(world, &mut stage.world);
        }
        if !std::mem::take(&mut self.is_settled) {
            self.stage.settle();
        }
        self.stage.get().note_birds();
        if let Some(skip) = &mut self.skip {
            if resume(skip) {
                // It counts as skipping until this tick is over.
                self.stage.get().is_skipped = true;
            }
        } else if !self.stage.get().look.dead {
            let order = self.stage.get().order.clone();
            for id in order.into_iter().take_while(|id| *id != PLAYER) {
                self.stage.step(id, portraits);
            }
        }
        let stage = &mut *self.stage.get();
        // The view never sinks back below where it was.
        stage.camera_floor = stage.camera_floor.min(stage.camera.y + 180.0);
        std::mem::swap(world, &mut stage.world);
        if let Some(player) = &mut stage.puppet {
            stage.actions.push(player.pose());
        }
        std::mem::take(&mut stage.actions)
    }

    /// A free player's own step ends with this question, before the room's edges
    /// and the wind move them on. Leave it out in a tick without such a step:
    /// [`Farewell::update`] asks by itself then, as it does for a player whom a
    /// scene moves.
    pub fn touch(&mut self, player: &Player) {
        let stage = &mut *self.stage.get();
        if stage.puppet.is_none() {
            let look = Body::look(player, stage.input.animation);
            stage.met = Some(stage.orb_met_by(look.hurtbox));
        }
    }

    /// The second half of a tick. `camera` is where the view is now.
    pub fn update(
        &mut self,
        camera: Point,
        player: &Player,
        world: &mut World,
        portraits: &mut dyn Portraits,
    ) -> Vec<Action> {
        {
            let stage = &mut *self.stage.get();
            stage.camera = camera;
            stage.look_at(player);
            std::mem::swap(world, &mut stage.world);
        }
        if self.skip.is_none() && !self.stage.get().look.dead {
            let order = self.stage.get().order.clone();
            for id in order.into_iter().skip_while(|id| *id != PLAYER) {
                self.stage.step(id, portraits);
            }
        }
        let gone = {
            let mut stage = self.stage.get();
            let is_gone = stage.wipe.as_mut().is_some_and(Wipe::update);
            is_gone.then(|| stage.wipe.take()).flatten()
        };
        if let Some(room) = gone.and_then(|wipe| wipe.leads_to) {
            // The player is left alone here, as their launch must outlast the
            // teleport.
            self.stage.teleport(room, Arrival::Thrown);
        }
        let stage = &mut *self.stage.get();
        // The original stops the player only after the teleport's own tick, by
        // when the scene with Granny has them.
        if std::mem::take(&mut self.stops_player)
            && let Some(player) = &mut stage.puppet
        {
            player.speed = Vec2::ZERO;
        }
        if std::mem::take(&mut stage.is_skipped) {
            self.skip = None;
            stage.cutscene = None;
        }
        std::mem::swap(world, &mut stage.world);
        if let Some(player) = &mut stage.puppet {
            stage.actions.push(player.pose());
        }
        std::mem::take(&mut stage.actions)
    }

    /// The level has moved its platforms in this tick, and the birds go along
    /// with those they sit on. The player, too, may be carried between the
    /// calls.
    pub fn platforms_moved(&mut self, world: &World) {
        let stage = &mut *self.stage.get();
        for &(id, start) in &stage.birds {
            let Some(bird) = stage.entities.get_mut(&id) else {
                continue;
            };
            // In the original, platforms move before a bird that a scene has
            // brought to the front, and after any other.
            let is_in_front = bird.depth == TOP;
            let mut at = if is_in_front { start } else { bird.position };
            let from = at;
            for &(id, was) in &stage.solids {
                let claws = Rect::new(at.x as i32 - 4, at.y as i32, 8, 2);
                if let Some(solid) = world.platform(id)
                    && claws.overlaps(was)
                {
                    let (x, y) = (solid.rect.x - was.x, solid.rect.y - was.y);
                    at = shifted(at, x as f32, y as f32);
                }
            }
            if !(is_in_front && stage.placed_bird == Some(id)) {
                bird.position = shifted(bird.position, at.x - from.x, at.y - from.y);
            }
        }
    }

    /// Starts to skip the running scene, as the pause menu offers. The next
    /// tick closes the screen. Returns false if there is nothing to skip.
    pub fn skip_cutscene(&mut self) -> bool {
        let scene = self.stage.get().scene;
        // Before the ending has its images, the game cannot be paused.
        let is_early = matches!(&self.stage.get().end, Some(end) if end.frame.is_none());
        let Some((cutscene, _)) = scene.filter(|_| self.skip.is_none() && !is_early) else {
            return false;
        };
        let mut stage = self.stage.get();
        stage.time_rate = 1.0;
        if cutscene == Cutscene::Ending {
            stage.actions.push(Action::StopGameplaySounds);
        }
        for entity in stage.entities.values_mut() {
            entity.is_leaving |= matches!(entity.part, Part::Speech(_));
        }
        self.skip = Some(Box::pin(skip(self.stage.clone())));
        true
    }

    /// Puts back what outlives the room. Call it once the room goes, and then
    /// drop this.
    pub fn leave(&mut self) -> Vec<Action> {
        let stage = &mut *self.stage.get();
        if stage.puppet.is_some() {
            stage.actions.push(Action::FreePlayer);
        }
        if stage.ascent.is_some() {
            stage.actions.extend([
                Action::FadeSky(0.0),
                Action::SetFlag("bgswap_9".into(), false),
                Action::SetFlag("beginswap_9".into(), false),
            ]);
        }
        if stage.ascended {
            stage.actions.push(Action::OpenWithChapterWipe);
        }
        let snapshots = std::mem::take(&mut stage.snapshots).into_iter();
        let snapshots = snapshots.map(|it| Action::SetSnapshot(it, false));
        stage.actions.extend(snapshots);
        std::mem::take(&mut stage.actions)
    }

    // What the level asks each tick

    /// A scene moves the player, so leave `Player::update` out.
    pub fn directs_player(&self) -> bool {
        self.stage.get().puppet.is_some()
    }

    pub fn in_cutscene(&self) -> Option<Cutscene> {
        self.stage.get().cutscene
    }

    pub fn skipping(&self) -> bool {
        self.skip.is_some()
    }

    /// How fast everything but the screen's fades runs. Ask before the tick.
    pub fn time_rate(&self) -> f32 {
        self.stage.get().time_rate
    }

    /// Whether Talk takes priority over a dash or jump at the player's turn.
    pub fn can_talk(&self) -> bool {
        self.stage.get().talkers().any(|(_, it)| it.is_near)
    }

    /// The player may fly out at the top.
    pub fn ignores_bounds(&self) -> bool {
        self.stage.get().ignores_bounds
    }

    /// While Badeline's orb leads the way, the lowest and the highest that the
    /// top of the view may be. The player also dies below the view then,
    /// unless it is at the room's bottom.
    pub fn camera_limits(&self) -> Option<(f32, f32)> {
        self.stage.get().orb_limits()
    }

    // For drawing

    /// The prompt to talk.
    pub fn prompt(&self) -> Option<Prompt> {
        let stage = self.stage.get();
        let (at, talker) = stage
            .talkers()
            .find(|(_, talker)| talker.disabled_for.is_none())?;
        Some(Prompt {
            at: shifted(at, talker.prompt.x, talker.prompt.y),
            is_lit: talker.is_near && talker.hover_time > 0.1,
        })
    }

    pub fn zoom(&self) -> Zoom {
        self.stage.get().zoom
    }

    /// What fades the whole screen in or out.
    pub fn wipe(&self) -> Shade {
        let stage = self.stage.get();
        Shade {
            opacity: stage.wipe.as_ref().map_or(0.0, Wipe::opacity),
            white: stage.wipes_white,
        }
    }

    /// Covers the room at depth -8500, or in front of everything if white.
    pub fn veil(&self) -> Shade {
        self.stage.get().veil
    }

    pub fn ascent(&self) -> Option<Ascent> {
        self.stage.get().ascent
    }

    pub fn last_launch(&self) -> Option<Launch> {
        self.stage.get().launch
    }

    /// Hides everything else.
    pub fn end_screen(&self) -> Option<EndScreen> {
        self.stage.get().end
    }

    /// Whether the hub's scene has yet to show this lock block.
    pub fn hides_lock(&self, id: i32) -> bool {
        let stage = self.stage.get();
        let mut locks = stage.hub.locks.iter();
        locks.any(|(lock, _, shows)| *lock == id && !shows)
    }

    /// Whether the hub's scene has yet to show the booster.
    pub fn hides_booster(&self) -> bool {
        self.stage.get().hub.booster == Some(false)
    }

    pub fn hides_player(&self) -> bool {
        let stage = self.stage.get();
        stage.puppet.as_ref().is_some_and(|player| !player.visible)
    }

    /// Draw the player over everything else in the room.
    pub fn player_in_front(&self) -> bool {
        self.stage.get().entities[&PLAYER].depth == TOP
    }

    /// The player's animation runs backwards.
    pub fn player_walks_backwards(&self) -> bool {
        let stage = self.stage.get();
        stage.puppet.as_ref().is_some_and(|player| player.backwards)
    }

    /// The image of the player's animation to hold, if a scene picks it.
    pub fn player_frame(&self) -> Option<PlayerFrame> {
        self.stage.get().puppet.as_ref()?.frame
    }

    /// Where to draw the player when a scene puts them between pixels.
    pub fn player_place(&self) -> Option<Point> {
        self.stage.get().puppet.as_ref()?.between
    }

    /// Everyone but the player, back to front.
    pub fn figures(&self) -> Vec<Figure> {
        let stage = self.stage.get();
        let entities = stage.order.iter().filter_map(|id| stage.entities.get(id));
        let seen = entities.filter(|entity| entity.visible);
        seen.filter_map(|entity| {
            Some(Figure {
                depth: entity.depth,
                position: entity.position,
                look: entity.look()?,
            })
        })
        .collect()
    }

    pub(crate) fn say_heart(&mut self, key: &str) {
        self.heart_text = Some(match key {
            "CH9_FAKE_HEART" => self.stage.open_line(Line::FakeHeart, &[]),
            "CH9_KEEP_GOING" => self.stage.open_line(Line::KeepGoing, &[Cue::HeartStep]),
            _ => unreachable!("unknown fake heart dialogue"),
        });
    }

    /// Include a newly opened box before the next tick sorts the cast.
    pub(crate) fn heart_text_open(&self) -> bool {
        self.heart_text.is_some_and(|id| {
            self.stage.get().entities.get(&id).is_some_and(|entity| {
                matches!(&entity.part, Part::Speech(speech) if speech.textbox.is_open())
            })
        })
    }

    pub(crate) fn skip_heart_text(&mut self) -> Vec<Action> {
        if let Some(id) = self.heart_text.take() {
            self.stage.remove(id);
            self.stage.release();
        }
        self.take_actions()
    }

    pub(crate) fn visible_orb(&self) -> Option<Point> {
        let stage = self.stage.get();
        let entity = stage.entities.get(&stage.boost?)?;
        matches!(&entity.part, Part::Boost(boost) if boost.shows_orb).then_some(entity.position)
    }

    /// Shows the open textbox, if any.
    pub fn with_textbox<T>(&self, draw: impl FnOnce(&Textbox) -> T) -> Option<T> {
        let stage = self.stage.get();
        stage.speech().map(|speech| draw(&speech.textbox))
    }
}

#[cfg(test)]
impl Farewell {
    /// Test control: shows the last launch's white veil and streaks at an opacity.
    pub(crate) fn set_launch_white(&mut self, white: f32) {
        let mut stage = self.stage.get();
        let launch = stage.launch.get_or_insert_with(Launch::default);
        launch.white = white;
        launch.has_streaks = true;
    }
}

impl Entity {
    fn look(&self) -> Option<Look> {
        Some(match &self.part {
            Part::Double(her) => Look::Badeline {
                moves: her.moves,
                facing: her.facing,
                scale: her.scale,
                float: her.float,
            },
            Part::Bird { sprite, .. }
            | Part::HubBird(sprite)
            | Part::Fling(Fling { sprite, .. }) => Look::Bird {
                image: sprite.image(),
                scale: sprite.scale,
                shines: matches!(self.part, Part::Bird { .. }),
            },
            Part::Granny(sprite, _) => Look::Granny {
                image: sprite.image(),
                mirrored: sprite.scale.0 < 0.0,
            },
            Part::Boost(boost) => Look::Boost {
                orb: boost.shows_orb.then(|| (boost.sprite.image(), boost.lean)),
                stretch: boost.stretch,
            },
            Part::Strike(strike) if strike.is_on => Look::Lightning(strike.lines()),
            _ => return None,
        })
    }
}

impl Stage {
    fn look_at(&mut self, player: &Player) {
        match &mut self.puppet {
            Some(puppet) => puppet.carry_to(player.position()),
            None => self.look = Body::look(player, self.input.animation),
        }
        self.dashes = player.dashes;
        self.max_dashes = player.inventory.dashes;
    }

    /// The orb that somebody with this hurtbox meets.
    fn orb_met_by(&self, hurtbox: Rect) -> Option<Id> {
        let waits = |entity: &Entity| {
            matches!(&entity.part, Part::Boost(it) if it.collides)
                && !entity.is_new
                && touches(entity.position, 16.0, hurtbox)
        };
        let mut entities = self.entities.iter();
        entities.rfind(|(_, it)| waits(it)).map(|(&id, _)| id)
    }

    fn talkers(&self) -> impl Iterator<Item = (Point, &Talker)> {
        self.entities.values().filter_map(|it| match &it.part {
            Part::Grave(talker) | Part::Granny(_, Some(talker)) => Some((it.position, talker)),
            _ => None,
        })
    }
}

impl Shared {
    fn add_player(&self) {
        let mut stage = self.get();
        let order = stage.next_id;
        stage.next_id += 1;
        let entity = Entity {
            depth: 0,
            order,
            position: Point::default(),
            active: true,
            visible: false,
            part: Part::Player,
            scripts: Vec::new(),
            first_key: 0,
            is_new: true,
            is_leaving: false,
            start: Once(None),
        };
        stage.entities.insert(PLAYER, entity);
    }

    fn add_from_map(&self, entity: &maps::Entity, room: &Room, save: &SaveData) {
        let at = in_world(entity.position, room);
        let session = save.session();
        let nodes = || entity.nodes.iter().map(|node| in_world(*node, room));
        let is_set = |name: &str| entity.attributes.bool(name) == Some(true);
        let text = |name: &str| entity.attributes.text(name);
        match entity.name.as_str() {
            "npc" if text("npc").as_deref() == Some("gravestone_10") => {
                let orb = nodes().next().unwrap_or_default();
                self.get().grave_orb = orb;
                if session.flag(GRAVE_FLAG) {
                    self.add_orb(orb);
                    return;
                }
                let area = Rect::new(-24, -8, 32, 8);
                let talker = Talker::new(area, point(-0.5, -20.0), false);
                self.add(1000, at, Part::Grave(talker));
            }
            "npc" if text("npc").as_deref() == Some("granny_10_never") => {
                let area = Rect::new(-20, -8, 40, 8);
                let talker = Talker::new(area, point(0.0, -24.0), true);
                let mut sprite = Sprite::new(&GRANNY_IDLE);
                sprite.scale.0 = -1.0;
                self.add(1000, at, Part::Granny(sprite, Some(talker)));
            }
            "SummitBackgroundManager" => {
                let id = self.add(SKY, at, Part::Stagehand);
                self.spawn(id, ascend(self.clone(), id));
            }
            "badelineBoost" => {
                let boost = Boost {
                    locks_camera: entity.attributes.bool("lockCamera") != Some(false),
                    can_skip: is_set("canSkip"),
                    is_last: is_set("finalCh9Boost"),
                    is_golden: is_set("finalCh9GoldenBoost"),
                    has_words: is_set("finalCh9Dialog"),
                    ..Boost::new(std::iter::once(at).chain(nodes()).collect())
                };
                let id = self.add(TOP, at, Part::Boost(boost));
                self.get().boost.get_or_insert(id);
            }
            "bird" => {
                let id = crate::save::EntityId::new(room.name.as_str(), entity.id);
                let is_past = is_set("onlyIfPlayerLeft") && self.feet().x > at.x;
                if session.do_not_load.contains(&id) || is_past {
                    return;
                }
                let bird = self.bring_bird(at, &BIRD_IDLE, -1.0);
                self.get().map_bird = Some((entity.id, bird));
                if text("mode").as_deref() == Some("MoveToNodes") {
                    let only_once = is_set("onlyOnce").then_some(entity.id);
                    let script = lead_on(self.clone(), bird, nodes().collect(), only_once);
                    self.spawn(bird, script);
                }
            }
            "flingBirdIntro" => {
                let crashes = is_set("crashes");
                let nodes: Vec<Point> = nodes().collect();
                self.add_fling(at, nodes, crashes, session.flag(MISSED_FLAG));
            }
            _ => {}
        }
    }

    fn add_fling(&self, at: Point, nodes: Vec<Point>, crashes: bool, is_missed: bool) {
        if !crashes && is_missed {
            return;
        }
        let perch = nodes.last().copied().unwrap_or(at);
        self.get().perch = perch;
        if self.feet().x > at.x {
            if crashes {
                self.bring_waiting_bird(perch, 0.0);
            }
            self.act(Action::StopCassetteBlocks);
            return;
        }
        let mut sprite = Sprite::new(if crashes { &BIRD_STRUGGLE } else { &BIRD_HOVER });
        sprite.scale.0 = if crashes { -1.0 } else { 1.0 };
        let fling = Fling {
            sprite,
            nodes,
            crashes,
            started: false,
            barrier: None,
            flight: None,
            sheds: false,
            is_silent: false,
        };
        let id = self.add(0, at, Part::Fling(fling));
        self.get().fling = Some(id);
        // Both start once the bird is in the room.
        self.on_join(id, move |stage| {
            let wall = shifted(at, 160.0, -200.0);
            let barrier = stage.add(0, wall, Part::Barrier(None));
            stage.fling(id, |fling| fling.barrier = Some(barrier));
            if !crashes {
                let top = stage.get().bounds.y as f32;
                stage.place(id, point(at.x - 150.0, top - 8.0));
                let flight = stage.spawn(id, fly_in(stage.clone(), id, at));
                stage.fling(id, |fling| fling.flight = Some(flight));
            }
        });
    }

    /// What the way in brings.
    fn arrive(&self, arrival: Arrival) {
        match arrival {
            Arrival::Start => self.act(Action::StartThinking),
            Arrival::Swapped => {
                self.act(Action::CancelWipe);
                self.set_max_dashes(1);
                let dashes = self.get().dashes.min(1);
                self.set_dashes(dashes);
                self.flash(1.0, false);
                self.shake(0.3);
                let (x, bottom) = (self.feet().x, self.get().bottom());
                let top = (bottom - 180) as f32;
                self.strike_down(point(x + 60.0, top), 10, 200.0, 0.0);
                self.strike_down(point(x + 220.0, top), 40, 200.0, 0.25);
                self.sound(LIGHTNING_STRIKES, Point::default());
            }
            Arrival::Launched => {
                self.act(Action::CancelWipe);
                self.act(Action::SetColorGrade("golden"));
                self.start_wipe(2.0, false);
            }
            Arrival::Transition | Arrival::Carried | Arrival::Thrown | Arrival::Other => {}
        }
    }
}

impl Talker {
    fn new(area: Rect, prompt: Point, must_face: bool) -> Talker {
        Talker {
            area,
            prompt,
            must_face,
            disabled_for: None,
            hover_time: 0.0,
            cooldown: 0.0,
            is_near: false,
        }
    }
}

/// The bird keeps ahead of the player, from node to node and then away.
async fn lead_on(stage: Shared, bird: Id, nodes: Vec<Point>, only_once: Option<i32>) {
    for index in 0..=nodes.len() {
        while distance(stage.body().center(), stage.at(bird)) >= 80.0 {
            frame().await;
        }
        stage.set_depth(bird, TOP);
        let event = Some("event:/new_content/game/10_farewell/bird_startle");
        nested(stage.startle(bird, event, 0.2, (1.0, 1.0))).await;
        if let Some(&node) = nodes.get(index) {
            nested(stage.fly_to(bird, node, 0.6, true)).await;
        }
    }
    let event = "event:/new_content/game/10_farewell/bird_relocate";
    stage.start_sound(Voice::Bird, event, stage.at(bird));
    if let Some(entity) = only_once {
        stage.act(Action::DoNotLoad(entity));
    }
    stage.play(bird, &BIRD_FLY);
    stage.turn_bird(bird, 1.0);
    stage
        .fly_out(bird, (20.0, -40.0), (140.0, -60.0), 200)
        .await;
}
