//! Mirror Temple's story: Theo at the entrance and in the mirror, his phone,
//! the great mirror and its torches, the void behind it where the player
//! steers a seeker, the long fall, Badeline on the way down, Theo in his
//! crystal, the reflection, and the big eye that ends the chapter. The things
//! that only this story moves are here too: temple eyes and mirrors, cracked
//! blocks and the barriers that stop seekers.
//!
//! [`Temple`] is all of this for one room. Make a new one with
//! [`Temple::load`] whenever a room loads, after its `World`, `Holdables` and
//! `Platforms` are made. Do what [`Temple::take_actions`] returns before the
//! room shows. Then, each tick:
//!
//! 1. `Holdables::before_player`. For `EyeballBroken` call
//!    [`Temple::break_eye`].
//! 2. [`Temple::before_player`], and do what it returns.
//! 3. `Player::update`, unless [`Temple::directs_player`].
//! 4. [`Temple::after_player`], and do what it returns.
//! 5. `Holdables::after_player`.
//!
//! Skip all of this on ticks that a freeze takes. The level also asks:
//!
//! - [`Temple::directs_player`]: while true, do not apply room edges either.
//!   [`Action::PosePlayer`] places the player. The camera stays put unless
//!   [`Temple::camera_follow`] says otherwise.
//! - [`Temple::skipping`]: while true, nothing else in the level moves.
//! - [`Temple::time_rate`]: how fast everything runs, this story included. The
//!   void slows down as the seeker comes near.
//! - [`Temple::in_cutscene`]: the pause menu offers a skip, not a retry.
//! - [`Temple::can_retry`]: false in the void.
//!
//! Pass on the events of the map's triggers to [`Temple::begin`], where Theo's
//! phone lies to [`Temple::place_phone`], and [`Temple::eyeball`] to
//! `Holdables` as a `Touchable`.
//!
//! The seekers that hunt the player are not here: this has only the one that
//! the player steers. Pass on what they do to barriers and cracked blocks to
//! [`Temple::flash_barrier`] and [`Temple::break_block`].
//!
//! As in the Prologue, `async` functions that [`resume`] steps once a tick
//! stand in for the original's coroutines, so that each takes as many frames.

use std::cell::{Cell, RefCell, RefMut};
use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, FRAC_PI_8, PI, TAU};
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use crate::motion::Tour;
use crate::dialog::{
    self, Color, Host, Language, Layout, Metrics, Portrait, SaveField, Text, Textbox,
};
use crate::entities::Effect;
use crate::holdables::Holdables;
use crate::maps::{self, Entity, Point, Room};
use crate::platforms::{Object, Platforms};
use crate::player::{Facing, Player, State, Vec2, vec2};
use crate::prologue::{Portraits, Pose, Zoom};
use crate::runtime::{Routine, DELTA, calc};
use crate::save::{AreaMode, EntityId, SaveData};
use crate::solids::{Actor, Axis, PlatformId, Rect, Surface, World};
use crate::triggers::Event;

/// The map entities that this module stands for. Of the `npc`s it takes
/// `theo_05_entrance`, `theo_05_inmirror` and `evil_05`.
pub const HANDLED: [&str; 8] = [
    "npc",
    "playerSeeker",
    "seekerBarrier",
    "templeBigEyeball",
    "templeCrackedBlock",
    "templeEye",
    "templeMirror",
    "templeMirrorPortal",
];

const ENTRANCE_FLAG: &str = "entrance";
const THEO_IN_MIRROR_FLAG: &str = "theoInMirror";
const SEE_THEO_FLAG: &str = "seeTheoInCrystal";
const FOUND_THEO_FLAG: &str = "foundTheoInCrystal";
const REFLECTION_FLAG: &str = "reflection";
const BADELINE_FLAGS: [&str; 4] = ["badeline_0", "badeline_1", "badeline_2", "badeline_3"];

const VOID_ROOM: &str = "void";
/// Where the player wakes up after the mirror or the void.
const AWAKE_ROOM: &str = "c-00";
const BADELINE_ROOM: &str = "c-01";
const AFTER_BADELINE_ROOM: &str = "c-01b";

const VOID_GRADE: &str = "templevoid";
const VOID_GLITCH: f32 = 0.05;
const VOID_PADDING: f32 = 32.0;
/// How dark a dark room still is once Theo has been seen.
const SOFT_DARK: f32 = 0.3;

pub(crate) const WALK_SPEED: f32 = 64.0;

const VIEW: (f32, f32) = (320.0, 180.0);

// ---------------------------------------------------------------------------
// What goes in and out
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Line {
    Entrance,
    Phone,
    TheoInMirror,
    Badeline0,
    Badeline1,
    Badeline2,
    Badeline3,
    SeeTheo,
    SeeTheoAgain,
    FoundTheo,
    Reflection,
}

/// Dialog keys, in the order of [`Line`].
const LINES: [&str; 11] = [
    "ch5_entrance",
    "CH5_PHONE",
    "ch5_theo_mirror",
    "ch5_shadow_maddy_0",
    "ch5_shadow_maddy_1",
    "ch5_shadow_maddy_2",
    "ch5_shadow_maddy_3",
    "ch5_see_theo",
    "ch5_see_theo_b",
    "ch5_found_theo",
    "ch5_reflection",
];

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
        let parse = |key: &&str| {
            let layout = Layout {
                language,
                metrics,
                max_line_width: width,
                lines_per_page: Some(lines),
                start_fade: 0.0,
                color: Color::LIGHT_GRAY,
                save,
                // Only `{%}` text draws from this, and the chapter has none.
                random: &mut |_| 0,
            };
            Text::parse(language.get(key), layout)
        };
        Ok(Texts {
            lines: LINES.iter().map(parse).collect::<dialog::Result<_>>()?,
        })
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Input {
    /// Confirm or cancel went down this tick. Either turns the textbox's pages.
    pub confirm: bool,
    pub cancel: bool,
    /// Where the stick or the keys point, from -1 to 1 on each axis.
    pub aim: Point,
    /// The dash button went down in the last 0.08 seconds, counted at
    /// [`Temple::time_rate`], and is still held: the original's
    /// `Input.Dash.Pressed`.
    pub dash: bool,
    /// Top left of the view.
    pub camera: Point,
    /// How far the map's triggers shift the camera from the player.
    pub camera_offset: Point,
    /// Seconds that the level has run, across rooms, counting this tick.
    pub clock: f32,
    /// Opacity of the dark right now.
    pub lighting: f32,
}

/// How the player comes into the room.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Arrival {
    /// Lies asleep at the spawn point and gets up: `Player::waking_up`.
    pub wakes_up: bool,
    pub cover: Cover,
}

/// What still covers the screen as a room loads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cover {
    #[default]
    Nothing,
    /// The black of the mirror's scene, which clears in two seconds.
    Black,
    /// The black of a skipped scene. Until it clears, nothing moves.
    Skip,
}

/// A sound that something later stops. One of each plays. Stop them all when
/// the room goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Voice {
    LeftTorch,
    RightTorch,
    MirrorScene,
    Badeline,
}

/// The original's particle types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Particle {
    /// `TempleMirrorPortal.P_CurtainDrop`
    CurtainDrop,
    /// `Seeker.P_BreakOut`
    BreakOut,
    /// `Seeker.P_Attack`
    Attack,
    /// `Seeker.P_HitWall`
    HitWall,
    /// `BadelineOldsite.P_Vanish`, in front of everything.
    Vanish,
    /// `Player.P_SummitLandA`
    LandA,
    /// `Player.P_SummitLandB`
    LandB,
}

/// Something for the level to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Sounds, screen shake and freezes, as for entities.
    Effect(Effect),
    PosePlayer(Pose),
    StartVoidSleep,
    StartDummy,
    StopDummy,
    PlacePlayer((i32, i32)),
    /// `Player::walk_dummy`, for the coming tick.
    WalkPlayer(Facing),
    /// Lets friction stop them.
    EndWalk,
    /// Stops them at once, at this x if they went past it.
    EndExactWalk(Option<i32>),
    /// Puts the player on the ground here, at rest. The part of a pixel that
    /// they have yet to move sideways stays.
    SettlePlayer((i32, i32)),
    FacePlayer(Facing),
    PlayerAnimation(&'static str),
    /// Move the player by whole pixels, already checked against solids.
    NudgePlayer {
        x: i32,
        y: i32,
    },
    /// The big eye throws the player off: `Player::explode_launch` from here,
    /// snapping up. Then what they hold goes, with a force of -0.8 and -0.25.
    LaunchPlayer {
        from: Point,
    },
    /// The big eye's wave hits the player: set the horizontal speed to -100,
    /// and the vertical one to 30 at most.
    PushPlayer,
    /// The player crossed the shaft's trigger: `Player.StateMachine.State = 20`.
    StartTempleFall { middle: f32 },
    SetDashes(i32),
    /// A scene lets the player go. Make their state the normal one, at the
    /// speed of the last pose: `Player::throw` does. A dash that a scene cut
    /// short would else go on.
    FreePlayer,
    /// Put a `Player::new` where the player is, facing the same way, and keep
    /// the followers.
    NewPlayer,
    /// The part of a pixel that the player moved in the scene but does not show
    /// yet: `Player::set_remainder`. Comes after the two above.
    SetRemainder(Vec2),
    /// The player dashes up to free Theo. Turn Dash Assist off, call
    /// `PlayerInput::disable`, then `Player::start_scripted_dash`, straight up.
    /// Take the player's events at once, as the freeze starts on this tick.
    DashUp,
    /// Until [`Action::EnableInput`], `PlayerInput::set_moves` with these.
    SetMoves {
        x: i32,
        y: i32,
    },
    /// `PlayerInput::enable`, and Dash Assist as it was.
    EnableInput,
    /// The seeker got the player. The level loses the followers it would lose
    /// in a death, but counts none, and keeps collected berries for the next
    /// room. [`Temple::captive`] says where to draw the body.
    Caught,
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
    StopAmbience,
    /// Theo takes a step. It sounds as the player's would on the ground there.
    Footstep(Point),
    /// Stop the music, without telling the session.
    StopMusic,
    /// Give the session this music, and play it.
    SetMusic(&'static str),
    /// Set this on the music that plays, without telling the session.
    SetMusicParameter {
        name: &'static str,
        value: f32,
    },
    /// Set the session's `layer6` and so on.
    SetMusicLayer {
        layer: i32,
        value: f32,
    },
    /// Set the opacity of the dark.
    SetLighting(f32),
    /// Set the session's `dark_room_alpha`.
    SetDarkRoomAlpha(f32),
    /// Set the session's colour grade, or clear it.
    SetColorGrade(Option<&'static str>),
    SetFlag(&'static str),
    /// Add this to the session's `do_not_load`.
    DoNotLoad(EntityId),
    /// Load this room, with the respawn point nearest to its top left corner,
    /// and put the player there. Keep the followers.
    ChangeRoom {
        room: &'static str,
        /// For [`Temple::load`].
        arrival: Arrival,
        /// Through the mirror. The session forgets its keys and is `dreaming`
        /// from now on, and the camera starts 8 pixels higher than usual.
        dreams: bool,
    },
    /// The chapter is done: collect the followers and register it. The scene
    /// goes on.
    CompleteArea,
    /// The screen is black. Go to the chapter's results.
    LeaveChapter,
    /// Close the opening circle of the screen here, on the 320x180 screen.
    FocusWipe(Point),
    /// Close the screen in the chapter's own way, in half a second.
    CloseWithChapterWipe,
    Particles {
        kind: Particle,
        count: u32,
        at: Point,
        /// How far from `at` they may appear.
        spread: Point,
        /// Radians. `None` leaves it to the kind.
        angle: Option<f32>,
    },
    /// A ring that warps the screen.
    Burst {
        at: Point,
        seconds: f32,
        radius: (f32, f32),
        strength: f32,
    },
    /// Throw a piece of debris of tileset `1` off each tile of a block.
    Debris {
        area: Rect,
        from: Point,
    },
    /// Leave an after-image of the seeker or of Badeline here.
    Trail(Shade),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shade {
    Seeker,
    Badeline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cutscene {
    Entrance,
    Phone,
    TheoInMirror,
    Portal,
    /// One of the four talks with Badeline, from 0.
    Badeline(usize),
    SeeTheo,
    SeeTheoAgain,
    FoundTheo,
    Reflection,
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

/// The direction from one point to another, of length 1, or zero.
fn direction(from: Point, to: Point) -> Point {
    let length = distance(from, to);
    if length == 0.0 {
        Point::default()
    } else {
        point((to.x - from.x) / length, (to.y - from.y) / length)
    }
}

fn toward(angle: f32, length: f32) -> Point {
    point(angle.cos() * length, angle.sin() * length)
}

fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    from + (to - from) * amount
}

fn lerp_point(from: Point, to: Point, amount: f32) -> Point {
    point(lerp(from.x, to.x, amount), lerp(from.y, to.y, amount))
}

/// Where `value` lies between `from` and `to`, on the way between the last two.
fn map(value: f32, from: f32, to: f32, start: f32, end: f32) -> f32 {
    lerp(start, end, ((value - from) / (to - from)).clamp(0.0, 1.0))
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

/// The part of the way left that a camera makes up in this time.
fn catch_up(delta: f32) -> f32 {
    1.0 - 0.01_f32.powf(delta)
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

/// The nearest of the eight directions, or zero.
fn eight_ways(aim: Point) -> Point {
    if aim == Point::default() {
        return aim;
    }
    let angle = ((aim.y.atan2(aim.x) + FRAC_PI_8) / FRAC_PI_4).floor() * FRAC_PI_4;
    let mut way = toward(angle, 1.0);
    if way.x.abs() < 0.5 {
        way.x = 0.0;
    } else if way.y.abs() < 0.5 {
        way.y = 0.0;
    }
    way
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

    fn range(&mut self, from: f32, to: f32) -> f32 {
        lerp(from, to, self.next())
    }

    /// A whole number below `end`.
    fn below(&mut self, end: usize) -> usize {
        (self.next() * end as f32) as usize
    }

    fn shake(&mut self) -> Point {
        let mut offset = || self.below(3) as f32 - 1.0;
        point(offset(), offset())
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
    THEO_IDLE: "characters/theo/theo", 0.1, run::<10>(0), THEO_IDLE;
    THEO_WALK: "characters/theo/theo", 0.1, run::<10>(50), THEO_WALK;

    // The level draws the player. This only tells when they are up.
    PLAYER_WAKES: "characters/player/wakeUp", 0.1, [
        0, 1, 2, 3, 4, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14,
    ];

    SEEKER_STATUE: "characters/monsters/predator", 0.07, [75], SEEKER_STATUE;
    SEEKER_HATCH: "characters/monsters/predator", 0.05, run::<28>(75), SEEKER_IDLE;
    SEEKER_IDLE: "characters/monsters/predator", 0.08, run::<20>(0), SEEKER_IDLE;
    SEEKER_SPOTTED: "characters/monsters/predator", 0.07, run::<5>(44), SEEKER_SPOTTED;
    SEEKER_ATTACKING: "characters/monsters/predator", 0.07, run::<5>(49), SEEKER_ATTACKING;
    SEEKER_FLIP: "characters/monsters/predator", 0.05, run::<3>(61), SEEKER_SPOTTED;

    CURTAIN_IDLE: "objects/temple/portal/portalcurtain", 0.08, [0], CURTAIN_IDLE;
    CURTAIN_FALL: "objects/temple/portal/portalcurtain", 0.08, run::<8>(0), CURTAIN_FALLEN;
    CURTAIN_FALLEN: "objects/temple/portal/portalcurtain", 0.08, [7], CURTAIN_FALLEN;
    TORCH_IDLE: "objects/temple/portal/portaltorch", 0.08, [0], TORCH_IDLE;
    TORCH_LIT: "objects/temple/portal/portaltorch", 0.08, run::<6>(1), TORCH_LIT;

    BACK_LID_OPEN: "scenery/temple/eye/bg_lid", 0.08, [0], BACK_LID_OPEN;
    BACK_LID_BLINK: "scenery/temple/eye/bg_lid", 0.08, [0, 1, 1, 2, 3, 0], BACK_LID_OPEN;
    BACK_BURST: "scenery/temple/eye/bg_burst", 0.08, run::<BURST_FRAMES>(0);
    FRONT_LID_OPEN: "scenery/temple/eye/fg_lid", 0.08, [0], FRONT_LID_OPEN;
    FRONT_LID_BLINK: "scenery/temple/eye/fg_lid", 0.08, [0, 1, 1, 2, 3, 0], FRONT_LID_OPEN;
    FRONT_BURST: "scenery/temple/eye/fg_burst", 0.08, run::<BURST_FRAMES>(0);

    EYEBALL_IDLE: "danger/templeeye/body", 0.08, [0], EYEBALL_IDLE;
    EYEBALL_BURST: "danger/templeeye/body", 0.08, [
        1, 2, 1, 2, 1, 2, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
    ];
}

/// How many images `scenery/temple/eye/bg_burst` and `fg_burst` have each.
const BURST_FRAMES: usize = 9;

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

/// The player while a scene moves them: the original's `Dummy` state and the
/// few others in which they have no say.
#[derive(Clone)]
struct Puppet {
    actor: Actor,
    /// The part of a pixel that a scene has put them past `actor`.
    offset: Point,
    speed: Vec2,
    facing: Facing,
    animation: &'static str,
    /// How fast the animation runs. Backwards when negative.
    rate: f32,
    /// Walking somewhere, which turns friction off.
    walking: bool,
    /// Picks animations by itself.
    animates: bool,
    /// Falls when nothing holds them up.
    falls: bool,
    mode: Mode,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Does what the scripts say.
    Dummy,
}

impl Puppet {
    fn new(body: &Body) -> Puppet {
        // The original stands a ducking player up.
        let mut actor = Actor::new(standing(body.x as i32, body.y as i32));
        actor.remainder = [body.remainder.x, body.remainder.y];
        Puppet {
            actor,
            offset: Point::default(),
            speed: body.speed,
            facing: body.facing,
            // Until it first moves, it looks as the player did.
            animation: match (body.flew, body.speed.y < 0.0) {
                (false, _) => "idle",
                (true, true) if body.speed.x.abs() > 90.0 => "jumpFast",
                (true, true) => "jumpSlow",
                (true, false) => "fallSlow",
            },
            rate: 1.0,
            walking: false,
            animates: true,
            falls: true,
            mode: Mode::Dummy,
        }
    }

    fn position(&self) -> (i32, i32) {
        (self.actor.rect.x + 4, self.actor.rect.bottom())
    }

    /// The part of a pixel not moved yet.
    fn remainder(&self) -> Vec2 {
        vec2(self.actor.remainder[0], self.actor.remainder[1])
    }

    /// Puts them between pixels, if need be.
    fn put(&mut self, at: Point) {
        let (x, y) = (at.x.floor(), at.y.floor());
        self.actor.rect = standing(x as i32, y as i32);
        self.offset = point(at.x - x, at.y - y);
    }

    fn pose(&self) -> Pose {
        Pose {
            position: self.position(),
            speed: self.speed,
            facing: self.facing,
            animation: self.animation,
        }
    }

    /// Plays this until told otherwise.
    fn act(&mut self, animation: &'static str) {
        self.animates = false;
        self.animation = animation;
    }

    fn slow_down(&mut self, on_ground: bool, delta: f32) {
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
            self.animation = match (on_ground, self.speed.x == 0.0) {
                (true, true) => "idle",
                (true, false) => "walk",
                (false, _) if self.speed.y < 0.0 => "jumpSlow",
                (false, _) => "fallSlow",
            };
        }
    }

    fn slide(&mut self, world: &World, delta: f32) {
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
fn standing(x: i32, y: i32) -> Rect {
    Rect::new(x - 4, y - 11, 8, 11)
}

/// Where a scene leaves the player.
#[derive(Clone, Copy)]
struct Settle {
    x: i32,
    y: i32,
    /// From there they drop to the ground, at most this far.
    drop: i32,
}

/// The player as the scripts see them, whoever moves them.
#[derive(Clone, Copy)]
struct Body {
    x: f32,
    y: f32,
    hitbox: Rect,
    /// What the eye, the seeker and the mirror can touch.
    hurtbox: Rect,
    facing: Facing,
    speed: Vec2,
    /// The part of a pixel not moved yet.
    remainder: Vec2,
    on_ground: bool,
    /// Whether their last move began in the air, so that they still look it.
    flew: bool,
    wall_left: bool,
    wall_right: bool,
    dead: bool,
}

impl Body {
    fn at(&self) -> Point {
        point(self.x, self.y)
    }

    fn center(&self) -> Point {
        center(self.hitbox)
    }

    fn wall(&self, side: i32) -> bool {
        if side < 0 {
            self.wall_left
        } else {
            self.wall_right
        }
    }
}

fn center(rect: Rect) -> Point {
    point(
        rect.x as f32 + rect.width as f32 / 2.0,
        rect.y as f32 + rect.height as f32 / 2.0,
    )
}

/// The player's body, once the seeker has them. It is no more than a picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Captive {
    /// The middle of their feet.
    pub position: Point,
    pub facing: Facing,
    /// An animation of the player's sprite in `Sprites.xml`.
    pub animation: &'static str,
    pub scale: f32,
    /// Set once the body has burst: seconds since, for the ring of dots that
    /// stands in for it.
    pub burst: Option<f32>,
    /// Where the seeker's push sends the body.
    push: Point,
    flies: bool,
    /// The screen closes, or has.
    closing: bool,
}

impl Captive {
    /// `push` has a length of 1, or none.
    fn new(body: &Body, push: Point) -> Captive {
        let mut captive = Captive {
            position: body.at(),
            facing: body.facing,
            animation: "deadside",
            scale: 1.0,
            burst: None,
            push,
            flies: false,
            closing: false,
        };
        if push.x.abs() > push.y.abs() {
            captive.facing = facing(-sign(push.x));
        } else if push != Point::default() {
            // Up or down, the body turns a little towards its back.
            let back = if body.facing == Facing::Right {
                PI
            } else {
                0.0
            };
            let angle = push.y.atan2(push.x);
            let turn = (back - angle + PI).rem_euclid(TAU) - PI;
            captive.push = toward(angle + turn.clamp(-0.5, 0.5), 1.0);
            captive.animation = if captive.push.y < 0.0 {
                "deadup"
            } else {
                "deaddown"
            };
        }
        captive
    }
}

// ---------------------------------------------------------------------------
// Who and what is in the rooms
// ---------------------------------------------------------------------------

/// Badeline as she leads the player down. She faces left and gives off a pale
/// violet red light 8 pixels above her feet, which fades from 20 to 60.
#[derive(Clone)]
pub struct Double {
    /// The middle of her feet.
    pub position: Point,
    /// An animation of the `badeline` sprite in `Sprites.xml`.
    pub animation: &'static str,
    /// Goes up whenever the animation starts over.
    pub starts: u32,
    /// How far to draw her below `position` as she floats.
    pub float: f32,
    /// She swells for a moment when her mood changes.
    pub scale: f32,
    /// Opacity, and that of her light. She fades as the player leaves.
    pub alpha: f32,
    float_angle: f32,
    swell: Wiggle,
    /// Her strong mood, as the textbox shows it.
    moody: bool,
}

impl Double {
    fn new(position: Point) -> Double {
        Double {
            position,
            animation: "fallSlow",
            starts: 0,
            float: 0.0,
            scale: 1.0,
            alpha: 1.0,
            float_angle: 0.0,
            swell: Wiggle::new(0.5, 4.0),
            moody: false,
        }
    }

    /// The middle of her collider.
    fn center(&self) -> Point {
        shifted(self.position, 0.0, -4.0)
    }

    fn play(&mut self, animation: &'static str) {
        if self.animation != animation {
            self.animation = animation;
            self.starts += 1;
        }
    }

    fn update(&mut self, speaker: Option<&Portrait>, delta: f32) {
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
            if !self.moody && mood == "angry" {
                self.swell.start();
            }
            self.play(mood);
        } else if self.moody {
            if self.animation == "angry" {
                self.swell.start();
            }
            self.play("fallSlow");
        }
        self.moody = mood.is_some();
        self.swell.update(delta);
        self.scale = 1.0 + 0.25 * self.swell.value();
        // The original sums this in 64 bits, and starts over after four turns.
        let turned = f64::from(self.float_angle) + f64::from(TAU * 0.25) * f64::from(delta);
        let round = f64::from(TAU * 4.0);
        self.float_angle = ((f64::from(turned as f32) + round) % round) as f32;
        self.float = self.float_angle.sin() * 2.0;
    }
}

#[derive(Clone)]
pub struct Theo {
    /// The middle of his feet.
    pub position: Point,
    /// Negative mirrors him: he then faces left.
    pub scale_x: f32,
    /// Shows in mirrors alone, and has no light.
    pub reflected: bool,
    /// Opacity of the light 12 pixels above his feet, which fades from 32 to
    /// 64.
    pub light: f32,
    animation: Animation,
    /// The scene with him has started.
    met: bool,
}

impl Theo {
    fn new(position: Point, reflected: bool) -> Theo {
        Theo {
            position,
            scale_x: 1.0,
            reflected,
            light: 1.0,
            animation: Animation::new(&THEO_IDLE),
            met: !reflected,
        }
    }

    /// The image's bottom centre goes on `position`.
    pub fn image(&self) -> Image {
        self.animation.image()
    }
}

/// Theo's phone, `characters/theo/phone`, with its bottom centre on `position`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Phone {
    pub position: Point,
    /// Its lawn green light blinks, and fades from 8 to 16.
    pub lit: bool,
}

/// The great mirror, `objects/temple/portal/portalframe`, with its torches and
/// its curtain.
#[derive(Clone)]
pub struct Portal {
    /// The middle of all its images.
    pub position: Point,
    /// Opacity of the whirl in the mirror.
    pub alpha: f32,
    /// Seconds, four times as fast, that the whirl has turned.
    pub spin: f32,
    /// How much the whirl warps what is there, times `alpha`.
    pub warp: f32,
    pub sparks: Vec<Spark>,
    /// Left and right.
    pub torches: [Torch; 2],
    pub curtain: Curtain,
    /// Touching it starts the scene.
    open: bool,
    torches_lit: usize,
}

/// A spark that the mirror draws in from all sides.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spark {
    /// Radians.
    pub angle: f32,
    /// From 0, far away, to 1, at the middle.
    pub percent: f32,
    seconds: f32,
}

#[derive(Clone)]
pub struct Torch {
    /// The image's origin, 32 pixels in and 64 down.
    pub position: Point,
    /// Opacity of the bloom, with a radius of 16.
    pub bloom: f32,
    /// Opacity of the light sea green light, which fades from 32 to 128.
    pub light: f32,
    animation: Animation,
}

impl Torch {
    fn new(position: Point) -> Torch {
        Torch {
            position,
            bloom: 0.0,
            light: 0.0,
            animation: Animation::new(&TORCH_IDLE),
        }
    }

    pub fn image(&self) -> Image {
        self.animation.image()
    }

    pub fn is_lit(&self) -> bool {
        self.animation.plays(&TORCH_LIT)
    }

    fn update(&mut self, delta: f32) {
        self.animation.update(delta);
        if self.is_lit() {
            if self.bloom > 0.5 {
                self.bloom -= delta;
            }
            self.light = approach(self.light, 1.0, delta);
        }
    }
}

/// The curtain before the mirror. Its fallen heap is a step to stand on.
#[derive(Clone)]
pub struct Curtain {
    platform: PlatformId,
    area: Rect,
    animation: Animation,
    fallen: bool,
    /// It fell this tick, and the solid is yet to know.
    falls: bool,
}

impl Curtain {
    /// The middle of the image goes on the portal's position.
    pub fn image(&self) -> Image {
        self.animation.image()
    }

    /// It lies in front of everything but the player.
    pub fn is_fallen(&self) -> bool {
        self.fallen
    }
}

/// The seeker that the player steers.
#[derive(Clone)]
pub struct Seeker {
    /// Which way it looks. Mirror the image when it is left.
    pub facing: Facing,
    pub scale: Point,
    /// How far to draw it from its position as it shakes.
    pub shake: Point,
    /// Out of its stone, and the player's to steer.
    pub awake: bool,
    actor: Actor,
    speed: Point,
    animation: Animation,
    /// Seconds left of a dash, and until its two after-images.
    dash: f32,
    trails: [f32; 2],
    shaking: f32,
}

impl Seeker {
    fn new(position: Point) -> Seeker {
        let rect = Rect::new(position.x as i32 - 5, position.y as i32 - 5, 10, 10);
        Seeker {
            facing: Facing::Right,
            scale: point(1.0, 1.0),
            shake: Point::default(),
            awake: false,
            actor: Actor::new(rect),
            speed: Point::default(),
            animation: Animation::new(&SEEKER_STATUE),
            dash: 0.0,
            trails: [0.0; 2],
            shaking: 0.0,
        }
    }

    /// The middle of its body, and of its image.
    pub fn position(&self) -> Point {
        center(self.actor.rect)
    }

    pub fn image(&self) -> Image {
        self.animation.image()
    }

    pub fn speed(&self) -> Point {
        self.speed
    }
}

/// A wall that a seeker's dash breaks, drawn from `objects/temple/breakBlock`.
#[derive(Clone, Copy, Debug)]
pub struct CrackedBlock {
    pub area: Rect,
    id: i32,
    platform: PlatformId,
    /// Stays broken when the player comes back.
    persistent: bool,
    broken: bool,
    frame: f32,
}

impl CrackedBlock {
    /// How many images `objects/temple/breakBlock` has.
    const FRAMES: f32 = 10.0;

    /// Which image it shows.
    pub fn frame(&self) -> usize {
        self.frame as usize
    }

    pub fn is_broken(&self) -> bool {
        self.broken
    }

    fn crumble(&mut self, delta: f32) {
        self.frame += delta * 15.0;
    }
}

/// Light that seekers bounce off. Nothing else notices it but Theo's crystal,
/// see `Holdables`.
#[derive(Clone, Copy, Debug)]
pub struct Barrier {
    pub area: Rect,
    /// Opacity of the flash after a hit, times a half.
    pub flash: f32,
    /// How calm its edge is, from 0 to 1.
    pub calm: f32,
    platform: PlatformId,
    flashing: bool,
    calm_timer: f32,
}

impl Barrier {
    fn fade(&mut self, delta: f32) {
        self.flash = approach(self.flash, 0.0, delta * 4.0);
        self.flashing = self.flash > 0.0;
    }
}

/// The eye at the end of the temple.
#[derive(Clone)]
pub struct Eyeball {
    /// The middle of its images.
    pub position: Point,
    /// Where `danger/templeeye/pupil` goes, from there. Gone once it bursts.
    pub pupil: Option<Point>,
    pub visible: bool,
    animation: Animation,
    bounce: Wiggle,
    pulse: Wiggle,
    pupil_target: Point,
    pupil_delay: f32,
    pupil_speed: f32,
    wave_timer: f32,
    /// Every other wave comes a second sooner.
    hurries: bool,
    /// Theo has hit it.
    triggered: bool,
    bursting: bool,
}

impl Eyeball {
    fn new(position: Point) -> Eyeball {
        Eyeball {
            position,
            pupil: Some(Point::default()),
            visible: true,
            animation: Animation::new(&EYEBALL_IDLE),
            bounce: Wiggle::new(0.5, 3.0),
            pulse: Wiggle::new(0.5, 3.0),
            pupil_target: Point::default(),
            pupil_delay: 0.0,
            pupil_speed: 40.0,
            wave_timer: 2.0,
            hurries: false,
            triggered: false,
            bursting: false,
        }
    }

    pub fn image(&self) -> Image {
        self.animation.image()
    }

    pub fn scale_x(&self) -> f32 {
        1.0 + 0.15 * self.bounce.value()
    }

    pub fn pupil_scale(&self) -> f32 {
        1.0 + 0.15 * self.pulse.value()
    }

    fn area(&self) -> Rect {
        Rect::new(
            self.position.x as i32 - 24,
            self.position.y as i32 - 32,
            48,
            64,
        )
    }
}

/// A wave from the big eye: the left half of `util/displacementcirclehollow`,
/// which warps the screen, 0.9 times as wide and 1.5 times as high.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wave {
    pub position: Point,
    /// Opacity, times 0.8.
    pub alpha: f32,
    has_hit: bool,
}

/// One of the small eyes in the walls, which watch Theo.
#[derive(Clone)]
pub struct Eye {
    pub position: Point,
    /// In the back wall, so behind everything. Its images start with
    /// `scenery/temple/eye/bg_` then, else with `fg_`.
    pub behind: bool,
    /// Where the pupil goes, from the middle. `None` once it bursts: then
    /// [`Eye::image`] is all there is.
    pub pupil: Option<Point>,
    target: Point,
    blink_timer: f32,
    animation: Animation,
}

impl Eye {
    /// The lid, or the burst.
    pub fn image(&self) -> Image {
        self.animation.image()
    }

    /// Looks there at once, unless it looks at the crystal already.
    fn stare(&mut self, crystal: Option<Crystal>) {
        if self.target == Point::default() {
            self.watch(crystal);
            self.pupil = Some(point(self.target.x * 3.0, self.target.y * 3.0));
        }
    }

    fn watch(&mut self, crystal: Option<Crystal>) {
        if let Some(crystal) = crystal {
            self.target = direction(self.position, crystal.center);
        }
    }

    /// Returns false once it is gone.
    fn update(
        &mut self,
        crystal: Option<Crystal>,
        clock: f32,
        delta: f32,
        random: &mut Random,
    ) -> bool {
        if let Some(pupil) = &mut self.pupil {
            let target = point(self.target.x * 3.0, self.target.y * 3.0);
            *pupil = approach_point(*pupil, target, delta * 16.0);
            self.watch(crystal);
            let mut blinks =
                crystal.is_some() && calc::scene_interval(clock, delta, 0.25) && random.next() < 0.01;
            self.blink_timer -= delta;
            if self.blink_timer <= 0.0 {
                self.blink_timer = random.range(1.0, 15.0);
                blinks = true;
            }
            if blinks {
                self.animation.play(if self.behind {
                    &BACK_LID_BLINK
                } else {
                    &FRONT_LID_BLINK
                });
            }
        }
        self.animation.update(delta);
        !self.animation.done
    }

    fn burst(&mut self) {
        self.pupil = None;
        self.animation = Animation::new(if self.behind {
            &BACK_BURST
        } else {
            &FRONT_BURST
        });
    }
}

/// A mirror on the wall, framed by the 8 by 8 pieces of `scenery/templemirror`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mirror {
    pub area: Rect,
    /// How far off it shows what is before it.
    pub reflection: Point,
}

/// Theo's crystal, as `Holdables` has it.
#[derive(Clone, Copy)]
struct Crystal {
    position: Point,
    center: Point,
}

impl Crystal {
    /// The middle of its top edge.
    fn top(self) -> Point {
        shifted(self.position, 0.0, -10.0)
    }
}

// ---------------------------------------------------------------------------
// What the scripts share
// ---------------------------------------------------------------------------

/// Black over the screen.
#[derive(Clone, Copy)]
struct Wipe {
    percent: f32,
    seconds: f32,
    /// To black, not from it.
    closing: bool,
    /// Only counts the time of the chapter's own wipe, which the level draws.
    is_temples: bool,
}

/// The black of the mirror's scene, behind the player.
#[derive(Clone, Copy)]
struct Shroud {
    alpha: f32,
    target: f32,
}

/// What becomes of the player after this tick.
#[derive(Clone, Copy, PartialEq)]
enum Release {
    Free,
    /// The original makes a new player here.
    New,
    /// To dash up into the crystal.
    Dash,
}

/// What a `{trigger}` in a text stands for.
#[derive(Clone, Copy)]
enum Cue {
    MadelineTurnsRight,
    TheoTurns,
    TheoLeaves,
    WalkToPhone,
    StandUp,
    BadelineLeaves,
    ZoomToTheo,
    MadelineTurnsLeft,
    Pause,
    Brighten,
    BreakCrystal,
    FallToKnees,
    CalmDown,
    GetUp,
}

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

    body: Option<Body>,
    puppet: Option<Puppet>,
    /// A forced pose while the actual player still takes each movement turn.
    player_animation: Option<&'static str>,
    release: Option<Release>,
    settles: Option<Settle>,
    /// Put the camera where it belongs for the player, after that.
    snaps_camera: bool,
    /// The camera follows the player, scene or not.
    follows: bool,
    /// The void's sleeper wakes: the `wakeUp` animation as it plays.
    waking: Option<Animation>,
    captive: Option<Captive>,
    /// The mirror draws them back this tick.
    drifts: bool,
    /// The wind of the mirror blows in the player's hair.
    windy: bool,

    crystal: Option<Crystal>,
    arms_pedestal: bool,
    ends_rescue: bool,
    shatters: bool,

    theo: Option<Theo>,
    phone: Option<Phone>,
    /// Where the scene leaves the player.
    mark: Point,
    badeline: Option<Double>,
    /// Where the map has her, and where she goes from there.
    lair: Point,
    nodes: Vec<Point>,
    /// One of her talks goes on.
    talking: bool,
    /// She has left before the end of it.
    moved: bool,

    portal: Option<Portal>,
    shroud: Option<Shroud>,
    /// The switches that light the torches, and whether they were pressed.
    switches: Vec<(PlatformId, bool)>,

    seeker: Option<Seeker>,
    blocks: Vec<CrackedBlock>,
    barriers: Vec<Barrier>,
    eyeball: Option<Eyeball>,
    waves: Vec<Wave>,
    /// It starts to move on the next tick.
    coming_wave: Option<Wave>,
    eyes: Vec<Eye>,
    mirrors: Vec<Mirror>,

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
    glitch: f32,
    padding: f32,
    whiteness: f32,

    random: Random,
    actions: Vec<Action>,
    /// Scripts that start on the next tick, before or after the player moves.
    early: Vec<Script>,
    late: Vec<Script>,
}

fn sound(event: &'static str, position: Point) -> Action {
    Action::Effect(Effect::Sound {
        event,
        position,
        parameters: Vec::new(),
    })
}

/// Without a direction, it shakes at random.
fn shake(direction: (f32, f32), seconds: f32) -> Action {
    Action::Effect(Effect::Shake { direction, seconds })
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

    /// Runs a script beside this one, from the next tick on, after the player
    /// moves.
    fn spawn(&self, script: impl Future<Output = ()> + 'static) {
        self.get().late.push(Box::pin(script));
    }

    /// The same, but before the player moves. It outlives a skipped scene.
    fn spawn_early(&self, script: impl Future<Output = ()> + 'static) {
        self.get().early.push(Box::pin(script));
    }

    fn act(&self, action: Action) {
        self.get().actions.push(action);
    }

    fn sound(&self, event: &'static str, at: Point) {
        self.act(sound(event, at));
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

    /// The original's `Tween`: `step` gets how far it has come, up to 1. Spawn
    /// it.
    async fn tween(self, seconds: f32, mut step: impl FnMut(&Shared, f32)) {
        let mut left = seconds;
        loop {
            left -= self.delta();
            step(&self, 1.0 - left.max(0.0) / seconds);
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
        let body = self.body();
        change(self.get().puppet.get_or_insert_with(|| Puppet::new(&body)))
    }

    /// Starts a scene, with the player in its hands.
    fn begin(&self, cutscene: Cutscene) {
        self.get().cutscene = Some(cutscene);
        self.puppet(|_| ());
    }

    /// Ends the scene and hands the player back.
    fn end(&self, flag: Option<&'static str>) {
        let stage = &mut *self.get();
        stage.actions.extend(flag.map(Action::SetFlag));
        stage.cutscene = None;
        stage.follows = false;
        if stage.puppet.is_some() {
            stage.release = Some(Release::Free);
        } else {
            stage.player_animation = None;
            stage.actions.push(Action::StopDummy);
        }
    }

    fn face(&self, facing: Facing) {
        self.puppet(|puppet| puppet.facing = facing);
    }

    fn play(&self, animation: &'static str) {
        self.puppet(|puppet| puppet.animation = animation);
    }

    fn theo<T>(&self, change: impl FnOnce(&mut Theo) -> T) -> T {
        change(self.get().theo.as_mut().expect("the script has Theo"))
    }

    fn badeline<T>(&self, change: impl FnOnce(&mut Double) -> T) -> T {
        let mut stage = self.get();
        change(stage.badeline.as_mut().expect("the script has Badeline"))
    }

    fn portal<T>(&self, change: impl FnOnce(&mut Portal) -> T) -> T {
        change(self.get().portal.as_mut().expect("the script has a portal"))
    }

    fn seeker<T>(&self, change: impl FnOnce(&mut Seeker) -> T) -> T {
        change(self.get().seeker.as_mut().expect("the script has a seeker"))
    }

    fn eyeball<T>(&self, change: impl FnOnce(&mut Eyeball) -> T) -> T {
        change(self.get().eyeball.as_mut().expect("the script has an eye"))
    }

    fn captive<T>(&self, change: impl FnOnce(&mut Captive) -> T) -> T {
        change(self.get().captive.as_mut().expect("the script has a body"))
    }

    fn crystal(&self) -> Crystal {
        self.get().crystal.expect("the script has Theo's crystal")
    }

    // The player

    /// Walks the player themselves, whom [`Action::StartDummy`] has stopped, to
    /// within four pixels of `x`, or to a wall.
    async fn walk_player_to(&self, x: f32) {
        let offset = || x - self.body().x;
        if offset().abs() <= 4.0 {
            return;
        }
        let side = sign(offset());
        let facing = facing(side);
        while offset().abs() > 4.0 && !self.body().wall(side) {
            self.act(Action::WalkPlayer(facing));
            frame().await;
        }
        self.act(Action::EndWalk);
    }

    /// The same, but to `x` itself.
    async fn walk_player_to_exactly(&self, x: i32) {
        let offset = || x as f32 - self.body().x;
        let side = sign(offset());
        if side == 0 {
            return;
        }
        let facing = facing(side);
        let mut snap = None;
        while offset() != 0.0 && !self.body().wall(side) {
            if sign(offset()) != side {
                snap = Some(x);
                break;
            }
            self.act(Action::WalkPlayer(facing));
            frame().await;
        }
        self.act(Action::EndExactWalk(snap));
    }

    /// Walks to within four pixels of `x`, or to a wall.
    async fn walk_to(&self, x: f32) {
        let offset = move || x - self.body().x;
        self.puppet(|_| ());
        if offset().abs() <= 4.0 {
            return;
        }
        self.start_walking(sign(offset()), false);
        while offset().abs() > 4.0 && !self.body().wall(sign(offset())) {
            self.speed_up(offset());
            frame().await;
        }
        self.stop_walking();
    }

    /// Walks to `x` itself, or to a wall.
    async fn walk_to_exactly(&self, x: i32, backwards: bool) {
        let offset = move || x as f32 - self.body().x;
        self.puppet(|_| ());
        let side = sign(offset());
        if side == 0 {
            return;
        }
        self.start_walking(side, backwards);
        // Backwards, only a wall in front of them would stop them.
        let front = if backwards { -side } else { side };
        while offset() != 0.0 && !self.body().wall(front) {
            self.speed_up(offset());
            if sign(offset()) != side {
                self.puppet(|puppet| puppet.actor.rect.x = x - 4);
                break;
            }
            frame().await;
        }
        self.puppet(|puppet| puppet.speed.x = 0.0);
        self.stop_walking();
    }

    fn start_walking(&self, side: i32, backwards: bool) {
        self.puppet(|puppet| {
            puppet.walking = true;
            puppet.rate = if backwards { -1.0 } else { 1.0 };
            puppet.facing = facing(if backwards { -side } else { side });
        });
    }

    fn stop_walking(&self) {
        self.puppet(|puppet| {
            puppet.walking = false;
            puppet.rate = 1.0;
            puppet.animation = "idle";
        });
    }

    fn speed_up(&self, offset: f32) {
        let target = sign(offset) as f32 * WALK_SPEED;
        let step = 1000.0 * self.delta();
        self.puppet(|puppet| puppet.speed.x = approach(puppet.speed.x, target, step));
    }

    // The others

    /// Theo walks to `x`.
    async fn move_theo(&self, x: f32) {
        self.theo(|theo| {
            theo.scale_x = sign(x - theo.position.x) as f32;
            theo.animation.play(&THEO_WALK);
        });
        self.step_theo();
        let mut speed = 0.0;
        // His reflection can go, with the scene, before he gets there.
        let walks = |stage: &Stage| stage.theo.as_ref().is_some_and(|theo| theo.position.x != x);
        while walks(&self.get()) {
            speed = approach(speed, 48.0, 160.0 * self.delta());
            let step = speed * self.delta();
            self.theo(|theo| theo.position.x = approach(theo.position.x, x, step));
            frame().await;
        }
        if let Some(theo) = &mut self.get().theo {
            theo.animation.play(&THEO_IDLE);
        }
        frame().await;
    }

    /// His reflection walks without a sound.
    fn step_theo(&self) {
        let stage = &mut *self.get();
        let theo = stage.theo.iter().filter(|theo| !theo.reflected);
        let steps = theo.map(|theo| Action::Footstep(theo.position));
        stage.actions.extend(steps);
    }

    /// Badeline darts to one of her places, whatever her script does.
    fn send_badeline(&self, index: usize) {
        let from = self.badeline(|her| her.position);
        let to = self.get().nodes[index];
        self.spawn_early(self.clone().tween(0.5, move |stage, percent| {
            let eased = cube_in_out(percent);
            let at = lerp_point(from, to, eased);
            let stage = &mut *stage.get();
            // The player can chase her out of the room before she is there.
            if let Some(her) = &mut stage.badeline {
                her.position = at;
            }
            if calc::scene_interval(stage.clock, stage.delta, 0.03) {
                stage.actions.push(Action::Particles {
                    kind: Particle::Vanish,
                    count: 2,
                    at: shifted(at, 0.0, -6.0),
                    spread: point(2.0, 2.0),
                    angle: None,
                });
            }
            let fast = (0.1..=0.9).contains(&eased);
            if fast && calc::scene_interval(stage.clock, stage.delta, 0.05) {
                stage.actions.push(Action::Trail(Shade::Badeline));
            }
        }));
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
        let step = |progress| self.get().zoom.factor = lerp(from, to, sine_in_out(progress));
        self.over(seconds, step).await;
        self.get().zoom.factor = to;
    }

    fn start_fade(&self, seconds: f32, closing: bool) {
        self.get().wipe = Some(Wipe {
            percent: 0.0,
            seconds,
            closing,
            is_temples: false,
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
}

// ---------------------------------------------------------------------------
// Theo at the entrance, his phone, and the mirror
// ---------------------------------------------------------------------------

async fn enter_temple(stage: Shared) {
    let theo = stage.theo(|theo| theo.position);
    let x = theo.x as i32 - 32;
    let y = stage.body().y as i32;
    stage.act(Action::StartDummy);
    stage.act(Action::PlacePlayer((x, y)));
    stage.act(Action::FacePlayer(Facing::Left));
    {
        let stage = &mut *stage.get();
        stage.mark = point(x as f32, y as f32);
        let focus = shifted(theo, -16.0 - stage.camera.x, -8.0 - stage.camera.y);
        stage.actions.push(Action::FocusWipe(focus));
    }
    stage.wait(2.0).await;
    stage.act(Action::FacePlayer(Facing::Right));
    stage.wait(0.3).await;
    nested(stage.move_theo(theo.x + 48.0)).await;
    let cues = &[Cue::MadelineTurnsRight, Cue::TheoTurns, Cue::TheoLeaves];
    nested(stage.say(Line::Entrance, cues)).await;
    end_entrance(&stage);
}

fn end_entrance(stage: &Shared) {
    let mark = stage.get().mark;
    stage.end(Some(ENTRANCE_FLAG));
    stage.act(Action::PlacePlayer((mark.x as i32, mark.y as i32)));
    stage.act(Action::FacePlayer(Facing::Right));
    stage.get().theo = None;
}

async fn find_phone(stage: Shared) {
    stage.begin(Cutscene::Phone);
    let side = sign(stage.phone_x() - stage.body().x);
    if side != 0 {
        stage.face(facing(side));
    }
    stage.wait(0.5).await;
    nested(stage.zoom_to(point(80.0, 60.0), 2.0, 0.5)).await;
    nested(stage.say(Line::Phone, &[Cue::WalkToPhone, Cue::StandUp])).await;
    nested(stage.zoom_back(0.5)).await;
    end_phone(&stage);
}

fn end_phone(stage: &Shared) {
    stage.get().phone = None;
    stage.end(None);
}

impl Shared {
    /// Where to stand to pick the phone up.
    fn phone_x(&self) -> f32 {
        let phone = self.get().phone;
        phone.expect("the script has a phone").position.x + 8.0
    }
}

async fn see_theo_in_mirror(stage: Shared) {
    stage.get().cutscene = Some(Cutscene::TheoInMirror);
    stage.act(Action::StartDummy);
    let theo = stage.theo(|theo| theo.position);
    nested(stage.walk_player_to(theo.x - 16.0)).await;
    stage.wait(0.5).await;
    stage.theo(|theo| theo.scale_x = -1.0);
    stage.wait(0.25).await;
    nested(stage.say(Line::TheoInMirror, &[])).await;
    let leaves = stage.clone();
    stage.spawn(async move { leaves.move_theo(theo.x + 64.0).await });
    stage.wait(0.4).await;
    let x = stage.get().mark.x as i32;
    nested(stage.walk_player_to_exactly(x)).await;
    end_theo_in_mirror(&stage);
}

fn end_theo_in_mirror(stage: &Shared) {
    let y = stage.body().y as i32;
    {
        let stage = &mut *stage.get();
        stage.settles = Some(Settle {
            x: stage.mark.x as i32,
            y,
            drop: 200,
        });
        stage.theo = None;
    }
    stage.end(Some(THEO_IN_MIRROR_FLAG));
}

// ---------------------------------------------------------------------------
// The great mirror
// ---------------------------------------------------------------------------

/// One of the room's two switches was dashed into.
async fn light_torch(stage: Shared, right: bool) {
    stage.wait(0.4).await;
    {
        let stage = &mut *stage.get();
        let portal = stage.portal.as_mut().expect("the switches have a mirror");
        let torch = &mut portal.torches[usize::from(right)];
        torch.animation.play(&TORCH_LIT);
        torch.bloom = 1.0;
        let (event, voice) = (
            if portal.torches_lit == 0 {
                "event:/game/05_mirror_temple/mainmirror_torch_lit_1"
            } else {
                "event:/game/05_mirror_temple/mainmirror_torch_lit_2"
            },
            if right {
                Voice::RightTorch
            } else {
                Voice::LeftTorch
            },
        );
        stage.actions.push(sound(event, torch.position));
        stage.actions.push(Action::StartSound {
            voice,
            event: "event:/game/05_mirror_temple/mainmirror_torch_loop",
            at: torch.position,
        });
        portal.torches_lit += 1;
    }
    if stage.get().a_side {
        let target = (stage.get().lighting - 0.2).max(0.0);
        loop {
            {
                let stage = &mut *stage.get();
                stage.light(stage.lighting - stage.delta);
                if stage.lighting <= target {
                    break;
                }
            }
            frame().await;
        }
    }
    stage.wait(0.15).await;
    if stage.portal(|portal| portal.torches_lit) < 2 {
        return;
    }
    stage.wait(0.1).await;
    let at = stage.portal(|portal| {
        portal.open = true;
        portal.curtain.animation.play(&CURTAIN_FALL);
        portal.curtain.falls = true;
        portal.position
    });
    stage.sound("event:/game/05_mirror_temple/mainmirror_reveal", at);
    stage.wait(0.1).await;
    for x in (0..120).step_by(12) {
        for y in (0..60).step_by(6) {
            stage.act(Action::Particles {
                kind: Particle::CurtainDrop,
                count: 1,
                at: shifted(at, (x - 57) as f32, (y - 27) as f32),
                spread: point(6.0, 3.0),
                angle: None,
            });
        }
    }
}

/// Never ends: the mirror whirls until the room goes.
async fn whirl(stage: Shared) {
    const SPARKS: usize = 50;
    let mut sparks = 0.0;
    loop {
        {
            let stage = &mut *stage.get();
            let delta = stage.delta;
            stage.light(approach(stage.lighting, 0.2, delta * 0.25));
            let portal = stage.portal.as_mut().expect("the script has a portal");
            portal.alpha = approach(portal.alpha, 1.0, delta);
            portal.spin += 4.0 * delta;
            if (sparks as usize) < SPARKS {
                // For as long as its turn lasts, it jumps about.
                let last = portal.sparks.get(sparks as usize);
                let spark = Spark {
                    angle: stage.random.range(0.0, TAU),
                    percent: last.map_or(0.0, |spark| spark.percent),
                    seconds: stage.random.range(0.5, 1.2),
                };
                portal.sparks.truncate(sparks as usize);
                portal.sparks.push(spark);
            }
            sparks += delta * 10.0;
            for spark in &mut portal.sparks {
                spark.percent = spark.percent % 1.0 + delta / spark.seconds;
            }
        }
        frame().await;
    }
}

async fn enter_mirror(stage: Shared) {
    let (at, a_side) = {
        let stage = stage.get();
        let portal = stage.portal.as_ref().expect("the script has a portal");
        (portal.position, stage.a_side)
    };
    let x = at.x as i32;
    stage.begin(Cutscene::Portal);
    stage.get().shroud = Some(Shroud {
        alpha: 0.0,
        target: 0.0,
    });
    stage.act(Action::SetDashes(1));
    if a_side {
        stage.act(Action::StopMusic);
    } else {
        stage.spawn(fade_music(stage.clone()));
    }
    stage.act(Action::StartSound {
        voice: Voice::MirrorScene,
        event: "event:/music/lvl5/mirror_cutscene",
        at,
    });
    stage.spawn(center_camera(stage.clone(), shifted(at, -160.0, -90.0)));
    nested(stage.walk_to_exactly(x, false)).await;
    stage.wait(0.25).await;
    nested(stage.walk_to_exactly(x - 16, false)).await;
    stage.wait(0.5).await;
    nested(stage.walk_to_exactly(x + 16, false)).await;
    stage.wait(0.25).await;
    stage.face(Facing::Left);
    stage.wait(0.25).await;
    nested(stage.walk_to_exactly(x, false)).await;
    stage.wait(0.1).await;
    stage.puppet(|puppet| puppet.act("lookUp"));
    stage.wait(1.0).await;
    stage.puppet(|puppet| puppet.animates = true);
    stage.spawn_early(whirl(stage.clone()));
    let view = stage.clone();
    stage.spawn(async move { view.zoom_to(point(160.0, 90.0), 3.0, 12.0).await });

    stage.wait(0.25).await;
    stage.get().windy = true;
    nested(stage.walk_to_exactly(stage.body().x as i32 + 12, true)).await;
    stage.wait(0.5).await;
    stage.puppet(|puppet| {
        puppet.facing = Facing::Right;
        puppet.falls = false;
        puppet.act("runWind");
    });
    // The mirror pulls them back and off their feet.
    while stage.puppet(|puppet| puppet.rate) > 0.0 {
        stage.get().drifts = true;
        frame().await;
    }
    stage.wait(0.5).await;
    stage.puppet(|puppet| {
        puppet.animation = "fallFast";
        puppet.rate = 1.0;
    });
    let (from, to) = (stage.body().at(), shifted(at, 0.0, 8.0));
    let step = |progress| {
        let at = lerp_point(from, to, sine_in_out(progress));
        stage.puppet(|puppet| puppet.put(at));
    };
    stage.over(0.5, step).await;
    {
        let stage = &mut *stage.get();
        stage.windy = false;
        stage.shroud = stage.shroud.map(|shroud| Shroud {
            target: 1.0,
            ..shroud
        });
    }
    stage.wait(2.0).await;
    stage.play("sleep");
    stage.wait(1.0).await;
    nested(stage.zoom_back(1.0)).await;
    if a_side {
        stage.act(Action::SetColorGrade(Some(VOID_GRADE)));
        let step = |progress| {
            let stage = &mut *stage.get();
            stage.glitch = progress * VOID_GLITCH;
            stage.padding = progress * VOID_PADDING;
        };
        stage.over(1.0, step).await;
    }
    loop {
        let warp = {
            let delta = stage.delta();
            stage.portal(|portal| {
                portal.warp -= delta * 2.0;
                portal.warp
            })
        };
        if warp <= 0.0 {
            break;
        }
        frame().await;
    }
    leave_through_mirror(&stage, Cover::Black);
}

fn leave_through_mirror(stage: &Shared, cover: Cover) {
    let stage = &mut *stage.get();
    stage.cutscene = None;
    let arrival = Arrival {
        wakes_up: !stage.a_side,
        cover,
    };
    stage.actions.push(Action::ChangeRoom {
        room: if stage.a_side { VOID_ROOM } else { AWAKE_ROOM },
        arrival,
        dreams: true,
    });
}

async fn center_camera(stage: Shared, target: Point) {
    while distance(stage.get().camera, target) > 1.0 {
        {
            let stage = &mut *stage.get();
            let part = catch_up(stage.delta);
            stage.move_camera(lerp_point(stage.camera, target, part));
        }
        frame().await;
    }
}

async fn fade_music(stage: Shared) {
    let fade = |value| {
        stage.act(Action::SetMusicParameter {
            name: "fade",
            value,
        });
    };
    let mut left = 1.0;
    while left > 0.0 {
        fade(left);
        frame().await;
        left -= stage.delta();
    }
    fade(0.0);
}

// ---------------------------------------------------------------------------
// The void
// ---------------------------------------------------------------------------

/// The seeker breaks out of its stone.
async fn hatch(stage: Shared) {
    frame().await;
    stage.get().glitch = VOID_GLITCH;
    stage.get().sleep_in_void();
    stage.wait(3.0).await;
    let from = stage.get().camera;
    stage.spawn_early(stage.clone().tween(2.0, move |stage, percent| {
        let stage = &mut *stage.get();
        let to = stage.seeker_view();
        let eased = crate::runtime::ease::sine_in_out(percent);
        stage.move_camera(lerp_point(from, to, eased));
    }));
    stage.wait(2.0).await;
    for _ in 0..2 {
        stage.seeker(|seeker| seeker.shaking = 0.5);
        stage.get().break_out();
        stage.wait(1.0).await;
    }
    stage.get().break_out();
    let at = stage.seeker(|seeker| {
        seeker.shaking = 1.0;
        seeker.animation.play(&SEEKER_HATCH);
        seeker.awake = true;
        seeker.position()
    });
    stage.sound("event:/game/05_mirror_temple/seeker_statue_break", at);
    stage.wait(0.8).await;
    stage.get().break_out();
}

/// The seeker has the player.
async fn fall_prey(stage: Shared) {
    let body = stage.captive(|body| *body);
    if body.push != Point::default() {
        stage.sound("event:/char/madeline/predeath", body.position);
        stage.captive(|body| body.scale = 1.5);
        stage.act(Action::Effect(Effect::Freeze(0.05)));
        frame().await;
        stage.captive(|body| body.flies = true);
        let from = body.position;
        let to = shifted(from, body.push.x * 24.0, body.push.y * 24.0);
        stage.spawn(stage.clone().tween(0.5, move |stage, percent| {
            stage.captive(|body| {
                if body.flies {
                    let eased = cube_out(percent);
                    body.position = lerp_point(from, to, eased);
                    body.scale = 1.5 - eased * 0.5;
                }
            });
        }));
        stage.wait(0.375).await;
    }
    let at = stage.captive(|body| {
        body.flies = false;
        body.position.y -= 5.0;
        body.burst = Some(0.0);
        body.position
    });
    stage.act(Action::Burst {
        at,
        seconds: 0.3,
        radius: (0.0, 80.0),
        strength: 1.0,
    });
    stage.act(shake((0.0, 0.0), 0.3));
    stage.sound("event:/char/madeline/death", at);
    stage.wait(DEATH_SECONDS * 0.65).await;
    stage.wait(0.3).await;
    close_over_captive(&stage);
}

/// How long the player's body takes to burst.
const DEATH_SECONDS: f32 = 0.834;

fn close_over_captive(stage: &Shared) {
    let is_first = !stage.captive(|body| std::mem::replace(&mut body.closing, true));
    if is_first {
        stage.spawn(leave_void(stage.clone()));
    }
}

async fn leave_void(stage: Shared) {
    stage.get().wipe = Some(Wipe {
        percent: 0.0,
        seconds: 0.5,
        closing: true,
        is_temples: true,
    });
    stage.act(Action::CloseWithChapterWipe);
    stage.wipe_done().await;
    frame().await;
    let stage = &mut *stage.get();
    stage.actions.extend([
        Action::SetColorGrade(None),
        Action::ChangeRoom {
            room: AWAKE_ROOM,
            arrival: Arrival {
                wakes_up: true,
                cover: Cover::Nothing,
            },
            dreams: false,
        },
    ]);
    stage.time_rate = 1.0;
    stage.glitch = 0.0;
    stage.anxiety = 0.0;
}

/// The fall into the temple's depths, and Badeline's first flight.
async fn lead_down(stage: Shared) {
    let lair = stage.get().lair;
    let (mut fell, mut hears_music) = (false, false);
    loop {
        let (player, top) = {
            let stage = stage.get();
            (stage.living(), stage.bounds.y)
        };
        if let Some(player) = player {
            if player.y > (top + 180) as f32 && !player.on_ground && !fell {
                let middle = (stage.get().bounds.x + 160) as f32;
                stage.act(Action::StartTempleFall { middle });
                fell = true;
            }
            if fell && !hears_music && player.on_ground {
                stage.act(Action::SetMusic("event:/music/lvl5/middle_temple"));
                hears_music = true;
            }
            if player.x > lair.x - 64.0 && player.y > lair.y - 32.0 {
                break;
            }
        }
        frame().await;
    }
    let edge = {
        let bounds = stage.get().bounds;
        (bounds.x + bounds.width + 8) as f32
    };
    stage.sound("event:/char/badeline/temple_move_first", lair);
    stage.send_badeline(0);
    while stage.badeline(|her| her.position.x) < edge {
        frame().await;
        let x = stage.body().x;
        stage.badeline(|her| {
            if x > her.position.x - 24.0 {
                her.position.x = x + 24.0;
            }
        });
    }
    stage.get().badeline = None;
}

/// She waits at each of her places, talks, and goes to the next.
async fn lead_on(stage: Shared, first: usize) {
    stage.wait(0.1).await;
    let places = stage.get().nodes.len().min(BADELINE_FLAGS.len());
    for index in first..places {
        while !stage.is_near_badeline() {
            frame().await;
        }
        stage.get().talking = true;
        let talk = Box::pin(talk_with_badeline(stage.clone(), index));
        stage.get().queue_scene(Cutscene::Badeline(index), talk);
        frame().await;
        while stage.get().talking {
            frame().await;
        }
    }
    stage.get().badeline = None;
}

impl Shared {
    fn is_near_badeline(&self) -> bool {
        let her = self.badeline(|her| her.position);
        let player = self.get().living();
        player.is_some_and(|player| distance(player.at(), her) <= 70.0)
    }
}

async fn talk_with_badeline(stage: Shared, index: usize) {
    stage.get().moved = false;
    stage.get().cutscene = Some(Cutscene::Badeline(index));
    stage.act(Action::StartDummy);
    stage.wait(0.25).await;
    if index == 3 {
        stage.get().player_animation = Some("tired");
        stage.wait(0.2).await;
    }
    while !stage.body().on_ground {
        frame().await;
    }
    let middle = lerp_point(
        stage.badeline(|her| her.center()),
        stage.body().center(),
        0.5,
    );
    let camera = stage.get().camera;
    let focus = shifted(middle, -camera.x, -camera.y - 12.0);
    nested(stage.zoom_to(focus, 2.0, 0.5)).await;
    let line = [
        Line::Badeline0,
        Line::Badeline1,
        Line::Badeline2,
        Line::Badeline3,
    ][index];
    nested(stage.say(line, &[Cue::BadelineLeaves])).await;
    if !stage.get().moved {
        chase_off(&stage, index);
    }
    nested(stage.zoom_back(0.5)).await;
    end_talk(&stage, index);
}

fn chase_off(stage: &Shared, index: usize) {
    let at = {
        let mut stage = stage.get();
        stage.moved = true;
        stage.lair
    };
    stage.act(Action::StartSound {
        voice: Voice::Badeline,
        event: "event:/char/badeline/temple_move_chats",
        at,
    });
    stage.send_badeline(index);
}

fn end_talk(stage: &Shared, index: usize) {
    let to = stage.get().nodes[index];
    stage.badeline(|her| her.position = to);
    stage.get().talking = false;
    stage.end(Some(BADELINE_FLAGS[index]));
}

// ---------------------------------------------------------------------------
// Theo in his crystal
// ---------------------------------------------------------------------------

async fn see_theo(stage: Shared, scene: Cutscene) {
    stage.get().cutscene = Some(scene);
    while !stage.get().living().is_some_and(|player| player.on_ground) {
        frame().await;
    }
    stage.puppet(|_| ());
    stage.wait(0.25).await;
    let side = sign(stage.crystal().position.x - stage.body().x);
    if side != 0 {
        stage.face(facing(side));
    }
    stage.wait(0.25).await;
    if scene == Cutscene::SeeTheo {
        let cues = &[
            Cue::ZoomToTheo,
            Cue::MadelineTurnsLeft,
            Cue::Pause,
            Cue::Brighten,
        ];
        nested(stage.say(Line::SeeTheo, cues)).await;
    } else {
        nested(stage.say(Line::SeeTheoAgain, &[])).await;
    }
    nested(stage.zoom_back(0.5)).await;
    end_see_theo(&stage);
}

/// The dark lets up, for good.
async fn brighten(stage: Shared) {
    nested(stage.zoom_back(0.5)).await;
    stage.wait(0.3).await;
    stage.act(Action::SetDarkRoomAlpha(SOFT_DARK));
    while stage.get().lighting != SOFT_DARK {
        {
            let stage = &mut *stage.get();
            stage.light(approach(stage.lighting, SOFT_DARK, stage.delta * 0.5));
        }
        frame().await;
    }
}

fn end_see_theo(stage: &Shared) {
    stage.act(Action::SetDarkRoomAlpha(SOFT_DARK));
    stage.get().light(SOFT_DARK);
    stage.end(Some(SEE_THEO_FLAG));
}

async fn find_theo(stage: Shared) {
    let theo = stage.crystal().position;
    stage.get().mark = shifted(theo, -24.0, 0.0);
    stage.begin(Cutscene::FoundTheo);
    stage.get().follows = true;
    stage.set_music_layer(0.0);
    nested(stage.walk_to(theo.x - 18.0)).await;
    stage.face(Facing::Right);
    nested(stage.say(Line::FoundTheo, &[Cue::BreakCrystal])).await;
    stage.wait(0.25).await;
    nested(stage.zoom_back(0.5)).await;
    end_found_theo(&stage);
}

impl Shared {
    fn set_music_layer(&self, value: f32) {
        self.act(Action::SetMusicLayer { layer: 6, value });
    }
}

/// She walks under the crystal and dashes up into it.
async fn break_crystal(stage: &Shared) {
    stage.get().arms_pedestal = true;
    nested(stage.walk_to(stage.crystal().position.x)).await;
    stage.wait(0.1).await;
    nested(stage.zoom_to(point(160.0, 90.0), 2.0, 0.5)).await;
    stage.puppet(|puppet| puppet.act("lookUp"));
    stage.wait(1.0).await;
    // The player does this one, so they get to move for a moment.
    stage.get().release = Some(Release::Dash);
    stage.wait(0.1).await;
    loop {
        let player = stage.body();
        if player.on_ground && player.speed.y >= 0.0 {
            break;
        }
        stage.act(Action::SetDashes(0));
        stage.act(Action::SetMoves { x: 0, y: -1 });
        frame().await;
    }
    stage.act(Action::EnableInput);
    let x = stage.get().mark.x as i32;
    nested(stage.walk_to_exactly(x, true)).await;
    stage.wait(1.5).await;
}

fn end_found_theo(stage: &Shared) {
    stage.puppet(|puppet| {
        puppet.facing = Facing::Right;
        puppet.speed = Vec2::ZERO;
    });
    stage.set_music_layer(1.0);
    stage.end(Some(FOUND_THEO_FLAG));
    // A skip can cut the dash short.
    stage.act(Action::EnableInput);
    let stage = &mut *stage.get();
    stage.settles = Some(Settle {
        x: stage.mark.x as i32,
        y: stage.mark.y as i32,
        drop: stage.bounds.height,
    });
    stage.release = Some(Release::New);
    stage.snaps_camera = true;
    stage.ends_rescue = true;
    stage.zoom = Zoom::default();
}

// ---------------------------------------------------------------------------
// The reflection, and the end
// ---------------------------------------------------------------------------

async fn face_reflection(stage: Shared) {
    stage.begin(Cutscene::Reflection);
    let mirror = {
        let mut stage = stage.get();
        stage.follows = true;
        center(stage.mirrors[0].area)
    };
    nested(stage.walk_to(mirror.x + 8.0)).await;
    stage.wait(0.2).await;
    stage.face(Facing::Left);
    stage.wait(0.3).await;
    let cues = &[Cue::FallToKnees, Cue::CalmDown, Cue::GetUp];
    nested(stage.say(Line::Reflection, cues)).await;
    nested(stage.zoom_back(0.5)).await;
    stage.end(Some(REFLECTION_FLAG));
}

async fn burst_eyeball(stage: Shared) {
    stage.eyeball(|eye| eye.bursting = true);
    stage.get().cutscene = Some(Cutscene::Ending);
    stage.act(Action::CompleteArea);
    stage.act(Action::Effect(Effect::Freeze(0.1)));
    frame().await;

    let start = stage.get().glitch;
    stage.spawn_early(stage.clone().tween(0.5, move |stage, percent| {
        stage.get().glitch = lerp(start, 0.0, percent);
    }));
    let player = stage.get().living();
    let cower = || {
        if stage.body().on_ground {
            stage.puppet(|puppet| puppet.act("shaking"));
        }
    };
    if player.is_some() {
        stage.puppet(|_| ());
        cower();
    }
    let view = stage.clone();
    stage.spawn_early(async move {
        let focus = view.get().crystal_focus();
        view.zoom_to(focus, 2.0, 0.5).await;
    });
    let view = stage.clone();
    stage.spawn_early(async move {
        // The view follows the crystal as it floats up.
        let step = |_| {
            let mut stage = view.get();
            stage.zoom.focus = stage.crystal_focus();
        };
        view.over(1.0, step).await;
    });
    {
        let stage = &mut *stage.get();
        stage.eyes.iter_mut().for_each(Eye::burst);
        stage.actions.push(shake((0.0, 0.0), 0.4));
    }
    // The crystal flies on for one more tick before it floats.
    let crystal = stage.clone();
    stage.spawn_early(async move { crystal.get().shatters = true });
    stage.eyeball(|eye| {
        eye.animation.play(&EYEBALL_BURST);
        eye.pupil = None;
    });
    stage.wait(2.0).await;
    if player.is_some() {
        cower();
    }
    stage.eyeball(|eye| eye.visible = false);
    loop {
        {
            let stage = &mut *stage.get();
            stage.whiteness += stage.delta;
            if stage.whiteness >= 1.0 {
                break;
            }
        }
        frame().await;
    }
    stage.wait(1.0).await;
    {
        let mut stage = stage.get();
        stage.cutscene = None;
        stage.leaving = true;
    }
    frame().await;
    stage.start_fade(0.5, true);
    stage.wipe_done().await;
    frame().await;
    stage.act(Action::LeaveChapter);
}

async fn hush(stage: Shared) {
    let mut left = 1.3;
    loop {
        left -= stage.delta();
        if left <= 0.0 {
            break stage.act(Action::StopMusic);
        }
        frame().await;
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
        Cutscene::Entrance => end_entrance(&stage),
        Cutscene::Phone => end_phone(&stage),
        Cutscene::TheoInMirror => end_theo_in_mirror(&stage),
        Cutscene::Portal => {
            leave_through_mirror(&stage, Cover::Skip);
            // The next room lifts the black.
            stage.get().cutscene = Some(scene);
            return;
        }
        Cutscene::Badeline(index) => end_talk(&stage, index),
        Cutscene::SeeTheo | Cutscene::SeeTheoAgain => end_see_theo(&stage),
        Cutscene::FoundTheo => end_found_theo(&stage),
        Cutscene::Reflection => stage.end(Some(REFLECTION_FLAG)),
        Cutscene::Ending => {
            stage.act(Action::StopGameplaySounds);
            stage.get().leaving = true;
            return stage.act(Action::LeaveChapter);
        }
    }
    stage.get().zoom = Zoom::default();
    stage.start_fade(0.25, false);
    // The pause menu still offers no retry until the room shows again.
    stage.get().cutscene = Some(scene);
    frame().await;
    lift_black(stage).await;
}

/// The end of a skip.
async fn lift_black(stage: Shared) {
    stage.wipe_done().await;
    frame().await;
    let mut stage = stage.get();
    stage.wipe = None;
    stage.cutscene = None;
}

async fn run_cue(stage: Shared, cue: Cue) {
    let stage = &stage;
    match cue {
        Cue::MadelineTurnsRight => stage.act(Action::FacePlayer(Facing::Right)),
        Cue::TheoTurns => stage.theo(|theo| theo.scale_x = -theo.scale_x),
        Cue::TheoLeaves => {
            let bounds = stage.get().bounds;
            nested(stage.move_theo((bounds.x + bounds.width + 32) as f32)).await;
        }
        Cue::WalkToPhone => {
            stage.wait(0.25).await;
            nested(stage.walk_to_exactly(stage.phone_x() as i32, false)).await;
            stage.face(Facing::Left);
            stage.wait(0.5).await;
            stage.puppet(|puppet| puppet.act("duck"));
            stage.wait(0.5).await;
        }
        Cue::StandUp => {
            stage.get().phone = None;
            stage.wait(0.6).await;
            stage.play("idle");
            stage.wait(0.2).await;
        }
        Cue::BadelineLeaves => {
            stage.wait(0.1).await;
            let scene = stage.get().cutscene;
            if let Some(Cutscene::Badeline(index)) = scene {
                chase_off(stage, index);
            }
            stage.wait(0.5).await;
            stage.get().player_animation = Some("tiredStill");
            stage.wait(0.5).await;
            stage.get().player_animation = Some("idle");
            stage.wait(0.6).await;
        }
        Cue::ZoomToTheo => {
            let camera = stage.get().camera;
            let middle = lerp_point(stage.body().at(), stage.crystal().position, 0.5);
            let focus = shifted(middle, -camera.x, -camera.y - 20.0);
            nested(stage.zoom_to(focus, 2.0, 0.5)).await;
        }
        Cue::MadelineTurnsLeft => {
            stage.wait(0.3).await;
            stage.face(Facing::Left);
            stage.wait(0.1).await;
        }
        Cue::Pause => stage.wait(1.0).await,
        Cue::Brighten => {
            stage.wait(0.1).await;
            let done = Rc::new(Cell::new(false));
            let (light, ended) = (stage.clone(), done.clone());
            stage.spawn(async move {
                brighten(light).await;
                ended.set(true);
            });
            stage.wait(0.2).await;
            stage.face(Facing::Right);
            stage.wait(0.1).await;
            while !done.get() {
                frame().await;
            }
        }
        Cue::BreakCrystal => break_crystal(stage).await,
        Cue::FallToKnees => {
            stage.wait(0.2).await;
            stage.puppet(|puppet| puppet.act("tired"));
            stage.wait(0.2).await;
            nested(stage.zoom_to(point(90.0, 116.0), 2.0, 0.5)).await;
            stage.wait(0.2).await;
        }
        Cue::CalmDown => {
            stage.wait(0.8).await;
            stage.play("tiredStill");
            stage.wait(0.4).await;
        }
        Cue::GetUp => stage.puppet(|puppet| {
            puppet.animates = true;
            puppet.animation = "idle";
        }),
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
    /// Starts a scene on the next tick, after the player moves.
    fn queue_scene(&mut self, scene: Cutscene, script: Script) {
        self.coming = Some(scene);
        self.late.push(script);
    }

    fn take_input(&mut self, input: Input) {
        self.input = input;
        self.camera = input.camera;
        self.clock = input.clock;
        self.lighting = input.lighting;
        self.delta = DELTA * self.time_rate;
    }

    fn look(&mut self, player: &Player, world: &World) {
        let dead = player.state() == State::Dead || self.captive.is_some();
        let mut body = if let Some(puppet) = &self.puppet {
            let (x, y) = puppet.position();
            Body {
                x: x as f32 + puppet.offset.x,
                y: y as f32 + puppet.offset.y,
                hitbox: puppet.actor.rect,
                // As tall as the hitbox less the two pixels at the feet.
                hurtbox: Rect::new(x - 4, y - 11, 8, 9),
                facing: puppet.facing,
                speed: puppet.speed,
                remainder: puppet.remainder(),
                on_ground: false,
                flew: false,
                wall_left: false,
                wall_right: false,
                dead,
            }
        } else {
            let (x, y) = player.position();
            let rect = |it: crate::player::Rect| Rect::new(it.x, it.y, it.width, it.height);
            Body {
                x: x as f32,
                y: y as f32,
                hitbox: rect(player.hitbox()),
                hurtbox: rect(player.hurtbox()),
                facing: player.facing,
                speed: player.speed,
                remainder: player.remainder(),
                on_ground: false,
                flew: !player.on_ground(),
                wall_left: false,
                wall_right: false,
                dead,
            }
        };
        body.on_ground = world.ground_below(body.hitbox, 1, true).is_some();
        body.wall_left = world.solid_at(body.hitbox.offset(-1, 0)).is_some();
        body.wall_right = world.solid_at(body.hitbox.offset(1, 0)).is_some();
        self.body = Some(body);
    }

    fn look_for_theo(&mut self, holdables: &Holdables) {
        let at = |it: Vec2| point(it.x, it.y);
        self.crystal = holdables.theo().map(|theo| Crystal {
            position: at(theo.position()),
            center: at(theo.center()),
        });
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

    /// The view on the seeker, or as it was without one.
    fn seeker_view(&self) -> Point {
        let seeker = self.seeker.as_ref();
        seeker.map_or(self.camera, |seeker| self.view_from(seeker.position()))
    }

    /// Where on the screen the crystal floats.
    fn crystal_focus(&self) -> Point {
        let top = self.crystal.map_or(self.camera, Crystal::top);
        shifted(top, -self.camera.x, -self.camera.y)
    }

    /// One tick of the player in a scene's hands.
    fn move_puppet(&mut self, world: &World) {
        let delta = self.delta;
        let Some(puppet) = &mut self.puppet else {
            return;
        };
        let rect = puppet.actor.rect;
        let on_ground = puppet.speed.y >= 0.0 && world.ground_below(rect, 1, true).is_some();
        match puppet.mode {
            Mode::Dummy => puppet.slow_down(on_ground, delta),
        }
        puppet.slide(world, delta);
    }

    /// The end of the fall.
    pub fn land(&mut self, feet: Point) {
        let dust = |kind, count, x, spread, angle| Action::Particles {
            kind,
            count,
            at: shifted(feet, x, 0.0),
            spread: point(spread, 0.0),
            angle: Some(angle),
        };
        self.actions.extend([
            sound("event:/char/madeline/mirrortemple_big_landing", feet),
            shake((0.0, 1.0), 0.5),
            dust(Particle::LandA, 12, 0.0, 3.0, -FRAC_PI_2),
            dust(Particle::LandB, 8, -2.0, 2.0, 3.403_392),
            dust(Particle::LandB, 8, 2.0, 2.0, -PI / 12.0),
        ]);
    }

    /// The mirror draws the player back, less and less.
    fn drift(&mut self, world: &World) {
        let delta = self.delta;
        if std::mem::take(&mut self.drifts)
            && let Some(puppet) = &mut self.puppet
        {
            let back = puppet.rate * 10.0 * delta;
            let up = (1.0 - puppet.rate) * 6.0 * delta;
            puppet.actor.move_by(world, Axis::X, back);
            puppet.actor.move_by(world, Axis::Y, -up);
            puppet.rate -= delta * 0.15;
        }
    }

    // The great mirror

    /// The curtain falls under the player, and lifts them.
    fn drop_curtain(&mut self, world: &mut World) {
        let Some(portal) = &mut self.portal else {
            return;
        };
        let curtain = &mut portal.curtain;
        if !std::mem::take(&mut curtain.falls) {
            return;
        }
        curtain.fallen = true;
        let area = curtain.area;
        world
            .platform_mut(curtain.platform)
            .expect("the curtain stays")
            .collidable = false;
        if let Some(player) = self.living() {
            let mut rect = player.hitbox;
            while rect.overlaps(area) && world.slide(&mut rect, Axis::Y, -1, false).is_none() {}
            self.nudge(0, rect.y - player.hitbox.y);
        }
        self.sync_curtain(world);
    }

    fn sync_curtain(&self, world: &mut World) {
        if let Some(portal) = &self.portal {
            let platform = world.platform_mut(portal.curtain.platform);
            platform.expect("the curtain stays").collidable = portal.curtain.fallen;
        }
    }

    fn nudge(&mut self, x: i32, y: i32) {
        if let Some(puppet) = &mut self.puppet {
            puppet.actor.rect = puppet.actor.rect.offset(x, y);
        } else if (x, y) != (0, 0) {
            self.actions.push(Action::NudgePlayer { x, y });
        }
        if let Some(body) = &mut self.body {
            body.x += x as f32;
            body.y += y as f32;
            body.hitbox = body.hitbox.offset(x, y);
            body.hurtbox = body.hurtbox.offset(x, y);
        }
    }

    /// Whoever walks against the heap of the curtain steps onto it.
    fn climb_curtain(&mut self, world: &World) {
        let area = match &self.portal {
            Some(portal) if portal.curtain.fallen => portal.curtain.area,
            _ => return,
        };
        let Some(player) = self.living().filter(|player| player.on_ground) else {
            return;
        };
        let aim = self.input.aim.x;
        let mut rect = player.hitbox;
        let side = if aim > 0.0 && area.offset(-1, 0).overlaps(rect) {
            1
        } else if aim < 0.0 && area.offset(1, 0).overlaps(rect) {
            -1
        } else {
            return;
        };
        world.slide(&mut rect, Axis::Y, area.y - player.hitbox.bottom(), true);
        world.slide(&mut rect, Axis::X, side, false);
        self.nudge(rect.x - player.hitbox.x, rect.y - player.hitbox.y);
    }

    /// Finds the switches that the player has dashed into since the last tick.
    fn pressed_switches(&mut self, platforms: &Platforms, world: &World) -> Vec<bool> {
        let middle = self.bounds.x as f32 + self.bounds.width as f32 / 2.0;
        let mut sides = Vec::new();
        for (platform, was_pressed) in &mut self.switches {
            let now = platforms.objects().iter().any(|object| {
                matches!(object, Object::DashSwitch(it) if it.platform == *platform && it.pressed)
            });
            if now && !*was_pressed {
                let x = world.platform(*platform).map_or(0, |it| it.rect.x);
                sides.push(x as f32 > middle);
            }
            *was_pressed = now;
        }
        sides
    }

    // The void

    fn break_out(&mut self) {
        let Some(middle) = self.seeker.as_ref().map(Seeker::position) else {
            return;
        };
        for index in 0..36 {
            let angle = index as f32 * PI / 18.0;
            let off = self.random.range(-PI / 90.0, PI / 90.0);
            let away = toward(angle + off, 12.0 + self.random.below(8) as f32);
            self.actions.push(Action::Particles {
                kind: Particle::BreakOut,
                count: 1,
                at: shifted(middle, away.x, away.y),
                spread: Point::default(),
                angle: Some(angle),
            });
        }
    }

    /// The seeker's image and its shaking, before the scripts.
    fn animate_seeker(&mut self) {
        let (clock, delta) = (self.clock, self.delta);
        let Some(seeker) = &mut self.seeker else {
            return;
        };
        let flips = seeker.animation.plays(&SEEKER_FLIP);
        seeker.animation.update(delta);
        if flips && !seeker.animation.plays(&SEEKER_FLIP) {
            seeker.facing = facing(-seeker.facing.sign());
        }
        if seeker.shaking > 0.0 {
            seeker.shaking -= delta;
            if seeker.shaking <= 0.0 {
                seeker.shake = Point::default();
            } else if calc::scene_interval(clock, delta, 0.05) {
                seeker.shake = self.random.shake();
            }
        }
    }

    /// Steers the seeker, after its script.
    fn update_seeker(&mut self, world: &mut World) {
        let delta = self.delta;
        let Some(seeker) = &mut self.seeker else {
            return;
        };
        seeker.scale.x = approach(seeker.scale.x, 1.0, 2.0 * delta);
        seeker.scale.y = approach(seeker.scale.y, 1.0, 2.0 * delta);
        if !seeker.awake || seeker.animation.plays(&SEEKER_HATCH) {
            return;
        }
        if seeker.dash > 0.0 {
            self.dash_on();
        } else {
            self.steer();
        }
        self.move_seeker(world);
        self.near_player();
    }

    fn dash_on(&mut self) {
        let (clock, delta) = (self.clock, self.delta);
        let Some(seeker) = &mut self.seeker else {
            return;
        };
        seeker.speed = approach_point(seeker.speed, Point::default(), 800.0 * delta);
        seeker.dash -= delta;
        if seeker.dash <= 0.0 {
            seeker.animation.play(&SEEKER_SPOTTED);
        }
        for left in &mut seeker.trails {
            if *left > 0.0 {
                *left -= delta;
                if *left <= 0.0 {
                    self.actions.push(Action::Trail(Shade::Seeker));
                }
            }
        }
        if calc::scene_interval(clock, delta, 0.04) {
            let way = direction(Point::default(), seeker.speed);
            self.actions.push(Action::Particles {
                kind: Particle::Attack,
                count: 2,
                at: shifted(seeker.position(), way.x * 4.0, way.y * 4.0),
                spread: point(4.0, 4.0),
                angle: Some(way.y.atan2(way.x)),
            });
        }
    }

    fn steer(&mut self) {
        let delta = self.delta;
        let aim = self.input.aim;
        let Some(seeker) = &mut self.seeker else {
            return;
        };
        let way = direction(Point::default(), aim);
        let mut speed = shifted(seeker.speed, way.x * 600.0 * delta, way.y * 600.0 * delta);
        let fast = speed.x.hypot(speed.y);
        if fast > 120.0 {
            let slower = approach(fast, 120.0, delta * 700.0) / fast;
            speed = point(speed.x * slower, speed.y * slower);
        }
        if way.y == 0.0 {
            speed.y = approach(speed.y, 0.0, 400.0 * delta);
        }
        if way.x == 0.0 {
            speed.x = approach(speed.x, 0.0, 400.0 * delta);
        }
        seeker.speed = speed;
        if way != Point::default() && seeker.animation.plays(&SEEKER_IDLE) {
            let at = seeker.position();
            seeker.animation.play(&SEEKER_SPOTTED);
            self.actions.push(Action::Burst {
                at,
                seconds: 0.5,
                radius: (8.0, 32.0),
                strength: 1.0,
            });
            let event = "event:/game/05_mirror_temple/seeker_playercontrolstart";
            self.actions.push(sound(event, at));
        }
        let side = sign(speed.x);
        if side != 0 && side != seeker.facing.sign() && side == sign(aim.x) && speed.x.abs() > 20.0
        {
            seeker.animation.play(&SEEKER_FLIP);
        }
        if self.input.dash {
            self.dash_seeker(eight_ways(aim));
        }
    }

    fn dash_seeker(&mut self, way: Point) {
        let Some(seeker) = &mut self.seeker else {
            return;
        };
        if seeker.dash <= 0.0 {
            self.actions.push(Action::Trail(Shade::Seeker));
            seeker.trails = [0.1, 0.25];
        }
        seeker.dash = 0.3;
        let way = if way == Point::default() {
            point(seeker.facing.sign() as f32, 0.0)
        } else {
            way
        };
        if way.x != 0.0 {
            seeker.facing = facing(sign(way.x));
        }
        seeker.speed = point(way.x * 400.0, way.y * 400.0);
        seeker.animation.play(&SEEKER_ATTACKING);
        seeker.scale = if way.x == 0.0 {
            point(0.6, 1.4)
        } else {
            point(1.4, 0.6)
        };
        let event = "event:/game/05_mirror_temple/seeker_dash";
        self.actions.push(shake((way.x, way.y), 0.3));
        self.actions.push(sound(event, seeker.position()));
    }

    fn move_seeker(&mut self, world: &mut World) {
        self.set_barriers(world, true);
        for axis in [Axis::X, Axis::Y] {
            let Some(seeker) = &mut self.seeker else {
                return;
            };
            let speed = match axis {
                Axis::X => seeker.speed.x,
                Axis::Y => seeker.speed.y,
            };
            let hit = seeker.actor.move_by(world, axis, speed * self.delta);
            if let Some(hit) = hit {
                self.stop_seeker(axis, sign(speed), hit.surface, world);
            }
        }
        self.set_barriers(world, false);
        let room = self.bounds;
        if let Some(seeker) = &mut self.seeker {
            // The middle of the seeker stays in the room.
            let rect = &mut seeker.actor.rect;
            rect.x = rect.x.clamp(room.x - 5, room.x + room.width - 5);
            rect.y = rect.y.clamp(room.y - 5, room.y + room.height - 5);
        }
    }

    fn set_barriers(&self, world: &mut World, collidable: bool) {
        for barrier in &self.barriers {
            if let Some(platform) = world.platform_mut(barrier.platform) {
                platform.collidable = collidable;
            }
        }
    }

    fn stop_seeker(&mut self, axis: Axis, side: i32, surface: Surface, world: &mut World) {
        let Some(seeker) = &mut self.seeker else {
            return;
        };
        let speed = match axis {
            Axis::X => &mut seeker.speed.x,
            Axis::Y => &mut seeker.speed.y,
        };
        if seeker.dash <= 0.0 {
            *speed = 0.0;
            return;
        }
        *speed *= -0.8;
        let at = seeker.position();
        let reach = side as f32 * 5.0;
        let (edge, spread, angle) = match (axis, side > 0) {
            (Axis::X, true) => (shifted(at, reach, 0.0), point(0.0, 4.0), PI),
            (Axis::X, false) => (shifted(at, reach, 0.0), point(0.0, 4.0), 0.0),
            (Axis::Y, true) => (shifted(at, 0.0, reach), point(4.0, 0.0), -FRAC_PI_2),
            (Axis::Y, false) => (shifted(at, 0.0, reach), point(4.0, 0.0), FRAC_PI_2),
        };
        seeker.scale = match axis {
            Axis::X => point(0.6, 1.4),
            Axis::Y => point(1.4, 0.6),
        };
        self.actions.push(Action::Particles {
            kind: Particle::HitWall,
            count: 12,
            at: edge,
            spread,
            angle: Some(angle),
        });
        let hit = match surface {
            Surface::Platform(id) => Some(id),
            Surface::Terrain => None,
        };
        let barrier = self.barriers.iter().position(|it| Some(it.platform) == hit);
        let event = if let Some(barrier) = barrier {
            self.flash_barrier(barrier);
            "event:/game/05_mirror_temple/seeker_hit_lightwall"
        } else {
            "event:/game/05_mirror_temple/seeker_hit_normal"
        };
        self.actions.push(sound(event, at));
        let block = self.blocks.iter().position(|it| Some(it.platform) == hit);
        if let Some(block) = block {
            self.actions.push(Action::Effect(Effect::Freeze(0.15)));
            self.break_block(block, at, world);
        }
    }

    /// The flash spreads to all barriers that touch.
    fn flash_barrier(&mut self, index: usize) {
        let barrier = &mut self.barriers[index];
        barrier.flash = 1.0;
        barrier.calm = 1.0;
        barrier.calm_timer = 1.0;
        barrier.flashing = true;
        let Rect {
            x,
            y,
            width,
            height,
        } = barrier.area;
        let taller = Rect::new(x, y - 2, width, height + 4);
        let wider = Rect::new(x - 2, y, width + 4, height);
        for other in 0..self.barriers.len() {
            let it = &self.barriers[other];
            if !it.flashing && (it.area.overlaps(taller) || it.area.overlaps(wider)) {
                self.flash_barrier(other);
            }
        }
    }

    fn break_block(&mut self, index: usize, from: Point, world: &mut World) {
        let block = &mut self.blocks[index];
        block.broken = true;
        if let Some(platform) = world.platform_mut(block.platform) {
            platform.collidable = false;
        }
        let event = "event:/game/05_mirror_temple/crackedwall_vanish";
        self.actions.push(sound(event, center(block.area)));
        self.actions.push(Action::Debris {
            area: block.area,
            from,
        });
        if block.persistent {
            let key = EntityId::new(self.room.clone(), block.id);
            self.actions.push(Action::DoNotLoad(key));
        }
    }

    fn sleep_in_void(&mut self) {
        self.player_animation = Some("asleep");
        self.actions.push(Action::StartVoidSleep);
    }

    /// The nearer the seeker, the slower the time and the worse the sleep.
    fn near_player(&mut self) {
        let Some((at, dashing)) = self
            .seeker
            .as_ref()
            .map(|it| (it.position(), it.dash > 0.0))
        else {
            return;
        };
        let Some(player) = self.living() else {
            self.time_rate = approach(self.time_rate, 1.0, self.delta);
            return;
        };
        let far = distance(at, player.at());
        if far < 200.0 && self.player_animation == Some("asleep") {
            self.waking = Some(Animation::new(&PLAYER_WAKES));
            self.player_animation = Some("wakeUp");
        } else if far < 100.0 && !self.waking.as_ref().is_some_and(|waking| !waking.done) {
            self.player_animation = Some("runFast");
            let away = if at.x > player.x { Facing::Left } else { Facing::Right };
            self.actions.push(Action::FacePlayer(away));
        }
        if far < 50.0 && !dashing {
            self.dash_seeker(direction(at, player.center()));
        }
        self.time_rate = map(far, 60.0, 220.0, 0.5, 1.0);
        let part = catch_up(self.delta);
        self.move_camera(lerp_point(self.camera, self.seeker_view(), part));
        self.anxiety = map(far, 0.0, 200.0, 0.25, 0.0) + self.random.range(0.0, 0.05);
        // The original takes the top of the view in whole pixels, but not the
        // rest.
        let top = self.camera.y.floor() - self.camera.y;
        self.anxiety_origin = point((player.x - self.camera.x) / VIEW.0, top / VIEW.1);
    }

    fn update_walls(&mut self) {
        let delta = self.delta;
        for block in self.blocks.iter_mut().filter(|block| block.broken) {
            block.crumble(delta);
        }
        self.blocks
            .retain(|block| block.frame < CrackedBlock::FRAMES);
        for barrier in &mut self.barriers {
            if barrier.flashing {
                barrier.fade(delta);
            } else if barrier.calm_timer > 0.0 {
                barrier.calm_timer -= delta;
            } else {
                barrier.calm = approach(barrier.calm, 0.0, delta);
            }
        }
    }

    // The big eye

    fn animate_eyeball(&mut self) {
        let delta = self.delta;
        if let Some(eye) = &mut self.eyeball {
            eye.animation.update(delta);
            eye.bounce.update(delta);
            eye.pulse.update(delta);
        }
    }

    fn update_eyeball(&mut self) {
        let (delta, player, crystal) = (self.delta, self.living(), self.crystal);
        let left = self.bounds.x as f32;
        let Some(eye) = &mut self.eyeball else {
            return;
        };
        let at = eye.position;
        if let Some(player) = player {
            self.actions.push(Action::SetMusicParameter {
                name: "eye_distance",
                value: map(player.x, left + 32.0, at.x - 32.0, 1.0, 0.0),
            });
            if !eye.bursting {
                self.glitch = map((at.x - player.x).abs(), 100.0, 900.0, 0.2, 0.0);
            }
        }
        if !eye.triggered && eye.wave_timer > 0.0 {
            eye.wave_timer -= delta;
            if eye.wave_timer <= 0.0 {
                if let Some(player) = player {
                    let far = (at.x - player.x).abs();
                    eye.wave_timer = map(far, 100.0, 500.0, 2.0, 3.0);
                    eye.hurries = !eye.hurries;
                    if eye.hurries {
                        eye.wave_timer -= 1.0;
                    }
                }
                self.coming_wave = Some(Wave {
                    position: shifted(at, 50.0, 0.0),
                    alpha: 0.0,
                    has_hit: false,
                });
                eye.pulse.start();
                eye.pupil_target = point(-1.0, 0.0);
                eye.pupil_speed = 120.0;
                eye.pupil_delay = eye.pupil_delay.max(0.5);
            }
        }
        if let Some(pupil) = &mut eye.pupil {
            let target = point(eye.pupil_target.x * 12.0, eye.pupil_target.y * 12.0);
            *pupil = approach_point(*pupil, target, delta * eye.pupil_speed);
        }
        eye.pupil_speed = approach(eye.pupil_speed, 40.0, delta * 400.0);
        let near = crystal.filter(|crystal| {
            let to = crystal.position;
            (at.x - to.x).abs() < 64.0 && (at.y - to.y).abs() < 64.0
        });
        if let Some(crystal) = near {
            eye.pupil_target = direction(at, crystal.center);
        } else if eye.pupil_delay < 0.0 {
            eye.pupil_target = toward(self.random.range(0.0, TAU), 1.0);
            eye.pupil_delay = [0.2, 1.0, 2.0][self.random.below(3)];
        } else {
            eye.pupil_delay -= delta;
        }
    }

    /// The player runs into the big eye or one of its waves.
    fn touch_eyeball(&mut self, player: Body, dashes: bool) {
        let mut thrown = false;
        if let Some(eye) = &mut self.eyeball
            && !eye.triggered
            && self.puppet.is_none()
            && eye.area().overlaps(player.hurtbox)
        {
            eye.bounce.start();
            thrown = true;
            let event = "event:/game/05_mirror_temple/eyewall_bounce";
            self.actions.push(sound(event, player.at()));
            self.actions.push(Action::LaunchPlayer {
                from: shifted(player.center(), 20.0, 0.0),
            });
        }
        let touched = player.hurtbox;
        for wave in &mut self.waves {
            let (left, top) = (wave.position.x - 30.0, wave.position.y - 100.0);
            let hits = left < touched.right() as f32
                && left + 48.0 > touched.x as f32
                && top < touched.bottom() as f32
                && top + 200.0 > touched.y as f32;
            if !hits || (dashes && !thrown) {
                continue;
            }
            if let Some(puppet) = &mut self.puppet {
                puppet.speed.x = -100.0;
                puppet.speed.y = puppet.speed.y.min(30.0);
            } else {
                self.actions.push(Action::PushPlayer);
            }
            if !std::mem::replace(&mut wave.has_hit, true) {
                let event = "event:/game/05_mirror_temple/eye_pulse";
                self.actions.push(sound(event, player.at()));
            }
        }
    }

    fn update_waves(&mut self) {
        let delta = self.delta;
        let edge = (self.bounds.x - 20) as f32;
        self.waves.retain_mut(|wave| {
            wave.position.x -= 300.0 * delta;
            wave.alpha = approach(wave.alpha, 1.0, delta * 4.0);
            wave.position.x >= edge
        });
    }

    fn update_eyes(&mut self, behind: bool) {
        let (crystal, clock, delta) = (self.crystal, self.clock, self.delta);
        let random = &mut self.random;
        self.eyes
            .retain_mut(|eye| eye.behind != behind || eye.update(crystal, clock, delta, random));
    }

    /// Theo, his phone and the torches.
    fn update_figures(&mut self) {
        let (clock, delta) = (self.clock, self.delta);
        if let Some(portal) = &mut self.portal {
            for torch in &mut portal.torches {
                torch.update(delta);
            }
        }
        if let Some(phone) = &mut self.phone
            && calc::scene_interval(clock, delta, 0.5)
        {
            phone.lit = !phone.lit;
        }
        if let Some(theo) = &mut self.theo
            && theo.animation.update(delta)
            && theo.animation.plays(&THEO_WALK)
            && theo.animation.frame.is_multiple_of(6)
            && !theo.reflected
        {
            self.actions.push(Action::Footstep(theo.position));
        }
    }

    /// Theo's light goes out as he leaves the room.
    fn shine_theo(&mut self) {
        let (room, delta) = (self.bounds, self.delta);
        if let Some(theo) = &mut self.theo {
            let at = theo.position;
            let is_here = at.x > (room.x - 16) as f32
                && at.y > (room.y - 16) as f32
                && at.x < (room.x + room.width + 16) as f32
                && at.y < (room.y + room.height + 16) as f32;
            theo.light = approach(theo.light, f32::from(u8::from(is_here)), delta * 2.0);
        }
    }
}

// ---------------------------------------------------------------------------
// The story of a room
// ---------------------------------------------------------------------------

pub struct Temple {
    stage: Shared,
    /// What people and things do comes before the player in each tick, and
    /// scenes after.
    early: Vec<Script>,
    late: Vec<Script>,
    /// The `{trigger}` that the textbox waits for.
    cue: Option<Script>,
    skip: Option<Script>,
}

impl Temple {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        let stage = &mut *self.stage.get();
        tour.all("temple theo", stage.theo.iter_mut().map(|it| &mut it.position));
        tour.all("temple badeline", stage.badeline.iter_mut().map(|it| &mut it.position));
        tour.all("captive", stage.captive.iter_mut().map(|it| &mut it.position));
        tour.all("staged crystal", stage.crystal.iter_mut().map(|it| &mut it.position));
    }

    /// A copy with a stage of its own. Scripts do not come along: see
    /// [`crate::runtime::copy_whole`].
    pub(crate) fn copy(&self) -> Temple {
        Temple {
            stage: self.stage.copy(),
            early: self.early.clone(),
            late: self.late.clone(),
            cue: self.cue.clone(),
            skip: self.skip.clone(),
        }
    }

    /// Sets up a room. `player` is the hitbox of a player who walks in from
    /// another room, and none when the level loads or they respawn: the walls
    /// that they stand in are gone.
    pub fn load(
        room: &Room,
        save: &SaveData,
        world: &mut World,
        texts: Rc<Texts>,
        arrival: Arrival,
        player: Option<Rect>,
    ) -> Temple {
        let session = save.session();
        let mut stage = Stage {
            texts,
            room: room.name.clone(),
            bounds: room.bounds,
            a_side: session.area.mode == AreaMode::Normal,
            input: Input::default(),
            camera: Point::default(),
            clock: 0.0,
            delta: DELTA,
            time_rate: 1.0,
            lighting: 0.0,
            body: None,
            puppet: None,
            player_animation: None,
            release: None,
            settles: None,
            snaps_camera: false,
            follows: false,
            waking: None,
            captive: None,
            drifts: false,
            windy: false,
            crystal: None,
            arms_pedestal: false,
            ends_rescue: false,
            shatters: false,
            theo: None,
            phone: None,
            mark: Point::default(),
            badeline: None,
            lair: Point::default(),
            nodes: Vec::new(),
            talking: false,
            moved: false,
            portal: None,
            shroud: (arrival.cover == Cover::Black).then_some(Shroud {
                alpha: 1.0,
                target: 0.0,
            }),
            switches: Vec::new(),
            seeker: None,
            blocks: Vec::new(),
            barriers: Vec::new(),
            eyeball: None,
            waves: Vec::new(),
            coming_wave: None,
            eyes: Vec::new(),
            mirrors: Vec::new(),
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
            glitch: 0.0,
            padding: 0.0,
            whiteness: 0.0,
            random: Random(0x9E37_79B9),
            actions: Vec::new(),
            early: Vec::new(),
            late: Vec::new(),
        };
        for entity in &room.entities {
            stage.place(entity, save, world, player);
        }
        if arrival.cover != Cover::Nothing && !stage.a_side {
            stage.actions.push(Action::SetMusicParameter {
                name: "fade",
                value: 1.0,
            });
        }
        if arrival.cover == Cover::Black && stage.a_side {
            stage.glitch = VOID_GLITCH;
        }
        // The portal loads a sleeping player immediately. A direct load
        // waits for the seeker's coroutine to run after its first yield.
        if arrival.cover != Cover::Nothing && stage.seeker.is_some() {
            stage.sleep_in_void();
        }
        // The eyes first look where the map has the crystal, before its pedestal
        // lifts it.
        let mut entities = room.entities.iter();
        if let Some(entity) = entities.find(|it| it.name == "theoCrystal") {
            let (x, y) = (room.bounds.x as f32, room.bounds.y as f32);
            let position = shifted(entity.position, x, y);
            let center = shifted(position, 0.0, -5.0);
            for eye in &mut stage.eyes {
                eye.stare(Some(Crystal { position, center }));
            }
        }
        let stage = Shared(Rc::new(RefCell::new(stage)));
        stage.start(session.flag(ENTRANCE_FLAG), |index| {
            session.flag(BADELINE_FLAGS[index])
        });
        let skip = (arrival.cover == Cover::Skip).then(|| -> Script {
            stage.start_fade(0.25, false);
            let mut now = stage.get();
            now.cutscene = Some(Cutscene::Portal);
            // The tick before this room, which began to lift it, counts too.
            now.wipe.iter_mut().for_each(Wipe::update);
            Box::pin(lift_black(stage.clone()))
        });
        Temple {
            stage,
            early: Vec::new(),
            late: Vec::new(),
            cue: None,
            skip,
        }
    }

    /// Emits the shaft landing coroutine's effects at the real player's feet.
    pub fn temple_landed(&mut self, player: &Player) -> Vec<Action> {
        let (x, y) = player.position();
        let mut stage = self.stage.get();
        stage.land(point(x as f32, y as f32));
        std::mem::take(&mut stage.actions)
    }

    /// What to do before the room shows.
    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.stage.get().actions)
    }

    /// Starts the scene that a trigger of the map asks for, on the next tick.
    /// Returns false for events that are not this chapter's, and for scenes
    /// that miss what they are about.
    pub fn begin(&mut self, event: Event) -> bool {
        let stage = self.stage.clone();
        let has_crystal = stage.get().crystal.is_some();
        let has_phone = stage.get().phone.is_some();
        let has_mirror = !stage.get().mirrors.is_empty();
        let (scene, script): (Cutscene, Script) = match event {
            Event::TheoPhone if has_phone => (Cutscene::Phone, Box::pin(find_phone(stage))),
            Event::SeeTheo if has_crystal => {
                let scene = Cutscene::SeeTheo;
                (scene, Box::pin(see_theo(stage, scene)))
            }
            Event::SeeTheoAgain if has_crystal => {
                let scene = Cutscene::SeeTheoAgain;
                (scene, Box::pin(see_theo(stage, scene)))
            }
            Event::FindTheo if has_crystal => (Cutscene::FoundTheo, Box::pin(find_theo(stage))),
            Event::TempleReflection if has_mirror => {
                (Cutscene::Reflection, Box::pin(face_reflection(stage)))
            }
            _ => return false,
        };
        self.stage.get().queue_scene(scene, script);
        true
    }

    /// Theo's phone lies here: the triggers' `PlaceTheoPhone`.
    pub fn place_phone(&mut self, position: Point) {
        self.stage.get().phone = Some(Phone {
            position,
            lit: true,
        });
    }

    /// Theo's crystal hit the big eye. Call this before the tick's
    /// [`Temple::before_player`].
    pub fn break_eye(&mut self) {
        let at = {
            let stage = &mut *self.stage.get();
            let Some(eye) = stage.eyeball.as_mut().filter(|eye| !eye.triggered) else {
                return;
            };
            eye.triggered = true;
            eye.bounce.start();
            eye.position
        };
        let stage = &self.stage;
        stage.act(Action::StopAmbience);
        stage.sound("event:/game/05_mirror_temple/eyewall_destroy", at);
        stage.spawn_early(hush(stage.clone()));
        stage.spawn_early(burst_eyeball(stage.clone()));
    }

    /// A hunting seeker bounced off this barrier: the seekers' `BarrierHit`.
    /// It flashes, with all that touch it.
    ///
    /// Call this and [`Temple::break_block`] in the tick of the hit, after
    /// [`Temple::before_player`]. Walls come after those seekers in each tick,
    /// so what was hit takes this tick's step here.
    pub fn flash_barrier(&mut self, platform: PlatformId) {
        let stage = &mut *self.stage.get();
        let hit = stage.barriers.iter().position(|it| it.platform == platform);
        if let Some(index) = hit {
            stage.flash_barrier(index);
            let delta = stage.delta;
            // Only those that the hit lit are at full strength.
            let lit = stage.barriers.iter_mut().filter(|it| it.flash == 1.0);
            lit.for_each(|barrier| barrier.fade(delta));
        }
    }

    /// A hunting seeker broke this cracked block: the seekers' `BlockBroken`.
    /// Then do what [`Temple::take_actions`] returns.
    pub fn break_block(&mut self, platform: PlatformId, from: Point, world: &mut World) {
        let stage = &mut *self.stage.get();
        let mut blocks = stage.blocks.iter();
        let hit = blocks.position(|it| it.platform == platform && !it.broken);
        if let Some(index) = hit {
            stage.break_block(index, from, world);
            stage.blocks[index].crumble(stage.delta);
        }
    }

    /// The first half of a tick.
    pub fn before_player(
        &mut self,
        input: Input,
        player: &Player,
        world: &mut World,
        holdables: &Holdables,
        platforms: &Platforms,
    ) -> Vec<Action> {
        {
            let stage = &mut *self.stage.get();
            stage.take_input(input);
            if stage.body.is_none() {
                stage.look_for_theo(holdables);
                let crystal = stage.crystal;
                for eye in &mut stage.eyes {
                    eye.stare(crystal);
                }
                stage.find_switches(platforms);
                stage.look(player, world);
            }
        }
        if self.skip.is_some() {
            return self.take_actions();
        }
        {
            let stage = &mut *self.stage.get();
            stage.look(player, world);
            if stage.living().is_none() && stage.captive.is_none() {
                stage.cutscene = None;
            }
        }
        let pressed = self.stage.get().pressed_switches(platforms, world);
        for right in pressed {
            self.stage
                .spawn_early(light_torch(self.stage.clone(), right));
        }
        {
            let stage = &mut *self.stage.get();
            self.early.append(&mut stage.early);
            self.late.append(&mut stage.late);
            stage.coming = None;
            let wave = stage.coming_wave.take();
            stage.waves.extend(wave);
            stage.update_figures();
            stage.update_eyes(true);
            stage.look_for_theo(holdables);
            stage.animate_seeker();
            stage.animate_eyeball();
        }
        self.early.retain_mut(|script| !resume(script));
        {
            let stage = &mut *self.stage.get();
            stage.shine_theo();
            if let Some(portal) = &mut stage.portal {
                portal.curtain.animation.update(stage.delta);
            }
            let falls = stage.portal.as_ref().is_some_and(|it| it.curtain.falls);
            stage.drop_curtain(world);
            if falls {
                stage.climb_curtain(world);
            }
        }
        self.meet_theo();
        let stage = &mut *self.stage.get();
        stage.update_seeker(world);
        stage.update_eyeball();
        stage.update_walls();
        std::mem::take(&mut stage.actions)
    }

    /// The second half of a tick. `portraits` hears from the textbox only
    /// while one is on screen.
    pub fn after_player(
        &mut self,
        player: &Player,
        world: &mut World,
        holdables: &mut Holdables,
        portraits: &mut dyn Portraits,
    ) -> Vec<Action> {
        if let Some(skip) = &mut self.skip {
            if resume(skip) {
                self.skip = None;
            }
            return self.finish(world, holdables);
        }
        {
            let stage = &mut *self.stage.get();
            if let Some(waking) = &mut stage.waking {
                waking.update(stage.delta * 2.0);
            }
            stage.move_puppet(world);
            stage.look(player, world);
            stage.look_for_theo(holdables);
        }
        self.touch(player);
        self.late.retain_mut(|script| !resume(script));
        self.stage.get().drift(world);
        let hurried = {
            let stage = self.stage.get();
            stage.input.confirm && stage.captive.is_some_and(|body| !body.closing)
        };
        if hurried {
            close_over_captive(&self.stage);
        }
        self.update_textbox(portraits);
        {
            let stage = &mut *self.stage.get();
            let delta = stage.delta;
            if let Some(her) = &mut stage.badeline {
                let speaker = stage.textbox.as_ref().and_then(Textbox::portrait);
                her.update(speaker, delta);
            }
            if let Some(captive) = &mut stage.captive {
                captive.burst = captive.burst.map(|seconds| seconds + delta);
            }
            stage.update_eyes(false);
            stage.update_waves();
            if let Some(shroud) = &mut stage.shroud {
                shroud.alpha = approach(shroud.alpha, shroud.target, delta * 0.5);
            }
            stage.climb_curtain(world);
        }
        self.finish(world, holdables)
    }

    /// Theo's reflection waits for the player to come by.
    fn meet_theo(&self) {
        let stage = &mut *self.stage.get();
        let Some(player) = stage.living() else {
            return;
        };
        if let Some(theo) = stage.theo.as_mut().filter(|theo| !theo.met)
            && player.x > theo.position.x - 64.0
        {
            theo.met = true;
            stage.mark = shifted(theo.position, 24.0, 0.0);
            let script = Box::pin(see_theo_in_mirror(self.stage.clone()));
            stage.queue_scene(Cutscene::TheoInMirror, script);
        }
    }

    /// What happens as the player touches things, after their move.
    fn touch(&self, player: &Player) {
        let stage = &mut *self.stage.get();
        let Some(body) = stage.living() else {
            return;
        };
        if let Some(portal) = &mut stage.portal
            && portal.open
            && Rect::new(
                portal.position.x as i32 - 60,
                portal.position.y as i32 - 32,
                120,
                64,
            )
            .overlaps(body.hurtbox)
        {
            portal.open = false;
            stage.queue_scene(Cutscene::Portal, Box::pin(enter_mirror(self.stage.clone())));
        }
        if let Some(seeker) = &stage.seeker
            && seeker.actor.rect.overlaps(body.hurtbox)
        {
            let push = direction(seeker.position(), body.at());
            stage.captive = Some(Captive::new(&body, push));
            stage.player_animation = None;
            stage.waking = None;
            stage.body = Some(Body { dead: true, ..body });
            stage.time_rate = 0.25;
            stage.actions.push(Action::Caught);
            stage.actions.push(shake((0.0, 0.0), 0.3));
            let scene = fall_prey(self.stage.clone());
            stage.late.push(Box::pin(scene));
        }
        stage.touch_eyeball(body, player.state() == State::Dash);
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
    fn finish(&self, world: &mut World, holdables: &mut Holdables) -> Vec<Action> {
        let stage = &mut *self.stage.get();
        if std::mem::take(&mut stage.arms_pedestal) {
            holdables.arm_pedestal(world);
        }
        if std::mem::take(&mut stage.shatters) {
            holdables.shatter_theo(stage.delta);
        }
        if let Some(to) = stage.settles.take() {
            let mut rect = standing(to.x, to.y);
            world.slide(&mut rect, Axis::Y, to.drop, true);
            match &mut stage.puppet {
                Some(puppet) => puppet.actor.rect = rect,
                None => stage.actions.push(Action::SettlePlayer((to.x, rect.bottom()))),
            }
        }
        if std::mem::take(&mut stage.ends_rescue) {
            holdables.finish_rescue(world);
        }
        if std::mem::take(&mut stage.snaps_camera)
            && let Some(puppet) = &stage.puppet
        {
            let (x, y) = puppet.position();
            let offset = stage.input.camera_offset;
            let at = point(x as f32 + offset.x, y as f32 + offset.y);
            stage.move_camera(stage.view_from(at));
        }
        if let Some(wipe) = &mut stage.wipe {
            wipe.update();
        }
        let pose = stage.puppet.as_ref().map(Puppet::pose);
        stage.actions.extend(pose.map(Action::PosePlayer));
        stage.actions.extend(stage.player_animation.map(Action::PlayerAnimation));
        if let Some(release) = stage.release.take() {
            let puppet = stage.puppet.take();
            let remainder = puppet.map_or(Vec2::ZERO, |it| it.remainder());
            let actions = &mut stage.actions;
            match release {
                Release::Free => {
                    actions.extend([Action::FreePlayer, Action::SetRemainder(remainder)]);
                }
                Release::New => actions.push(Action::NewPlayer),
                Release::Dash => actions.extend([
                    // What the player did before the scene must not count.
                    Action::NewPlayer,
                    Action::SetRemainder(remainder),
                    Action::DashUp,
                    Action::SetDashes(0),
                ]),
            }
        }
        std::mem::take(&mut stage.actions)
    }

    /// Call this as the player walks out to the next room, with how far the
    /// transition has come, from 0 to 1. Badeline fades.
    pub fn update_transition(&mut self, progress: f32) {
        if let Some(her) = &mut self.stage.get().badeline {
            her.alpha = 1.0 - (progress * 2.0).min(1.0);
        }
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
        self.late.clear();
        self.cue = None;
        let mut stage = self.stage.get();
        stage.late.clear();
        stage.textbox = None;
        stage.release = None;
        self.skip = Some(Box::pin(skip(self.stage.clone(), scene)));
        true
    }

    // What the level asks each tick

    /// A scene moves the player, or there is only a body left.
    pub fn directs_player(&self) -> bool {
        let stage = self.stage.get();
        stage.puppet.is_some() || stage.captive.is_some()
    }

    /// While a scene directs the player, whether the camera follows them all
    /// the same, and how many times as slack as usual.
    pub fn camera_follow(&self, player: &Player) -> Option<f32> {
        if player.state() == State::TempleFall {
            return Some(8.0);
        }
        let stage = self.stage.get();
        stage.puppet.as_ref()?;
        stage.follows.then_some(1.0)
    }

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

    /// Whether the pause menu offers a retry. The void has none.
    pub fn can_retry(&self) -> bool {
        self.stage.get().seeker.is_none()
    }

    pub fn time_rate(&self) -> f32 {
        self.stage.get().time_rate
    }

    /// Where the big eye is, until Theo hits it.
    pub fn eyeball(&self) -> Option<Rect> {
        let stage = self.stage.get();
        let eye = stage.eyeball.as_ref().filter(|eye| !eye.triggered);
        eye.map(Eyeball::area)
    }

    // For drawing. Each borrows the stage, so let go before the next update.

    /// How fast the player's animation runs. It runs back when negative.
    pub fn player_rate(&self) -> f32 {
        let stage = self.stage.get();
        if stage.player_animation == Some("wakeUp") {
            return 2.0;
        }
        stage.puppet.as_ref().map_or(1.0, |puppet| puppet.rate)
    }

    /// How far to draw the player from where they are.
    pub fn player_offset(&self) -> Point {
        let stage = self.stage.get();
        let puppet = stage.puppet.as_ref();
        puppet.map_or(Point::default(), |puppet| puppet.offset)
    }

    /// A strong wind blows the player's hair to the left.
    pub fn wind_in_hair(&self) -> bool {
        self.stage.get().windy
    }

    /// The player's body, once the seeker has them.
    pub fn captive(&self) -> Option<Captive> {
        self.stage.get().captive
    }

    pub fn zoom(&self) -> Zoom {
        self.stage.get().zoom
    }

    /// How much the screen warps, and from where, as parts of its size.
    pub fn anxiety(&self) -> (f32, Point) {
        let stage = self.stage.get();
        (stage.anxiety, stage.anxiety_origin)
    }

    /// How much the screen glitches: the original's `Glitch.Value`.
    pub fn glitch(&self) -> f32 {
        self.stage.get().glitch
    }

    /// Pixels of black around the 320x180 screen, left and right.
    pub fn padding(&self) -> f32 {
        self.stage.get().padding
    }

    /// Opacity of the black over the room, but behind the player while they
    /// float before the mirror, two pixels or more off the ground.
    pub fn shroud(&self) -> f32 {
        self.stage.get().shroud.map_or(0.0, |shroud| shroud.alpha)
    }

    /// Opacity of the black over everything.
    pub fn darkness(&self) -> f32 {
        let wipe = self.stage.get().wipe.filter(|wipe| !wipe.is_temples);
        wipe.map_or(0.0, |wipe| {
            if wipe.closing {
                cube_out(wipe.percent)
            } else {
                1.0 - cube_in(wipe.percent)
            }
        })
    }

    /// Opacity of the white over everything, as the big eye dies.
    pub fn whiteness(&self) -> f32 {
        self.stage.get().whiteness.min(1.0)
    }

    pub fn draw_with<T>(&self, draw: impl FnOnce(Cast<'_>) -> T) -> T {
        let stage = self.stage.get();
        draw(Cast {
            mirrors: &stage.mirrors,
            eyes: &stage.eyes,
            portal: stage.portal.as_ref(),
            theo: stage.theo.as_ref(),
            phone: stage.phone.as_ref(),
            seeker: stage.seeker.as_ref(),
            blocks: &stage.blocks,
            barriers: &stage.barriers,
            eyeball: stage.eyeball.as_ref(),
            badeline: stage.badeline.as_ref(),
            waves: &stage.waves,
            textbox: stage.textbox.as_ref(),
        })
    }
}

/// What [`Temple::draw_with`] shows, back to front. The eyes that are not
/// `behind` go in front of the walls, and the fallen curtain in front of all
/// but the player.
#[derive(Clone, Copy)]
pub struct Cast<'a> {
    pub mirrors: &'a [Mirror],
    pub eyes: &'a [Eye],
    pub portal: Option<&'a Portal>,
    pub theo: Option<&'a Theo>,
    pub phone: Option<&'a Phone>,
    pub seeker: Option<&'a Seeker>,
    pub blocks: &'a [CrackedBlock],
    pub barriers: &'a [Barrier],
    pub eyeball: Option<&'a Eyeball>,
    pub badeline: Option<&'a Double>,
    pub waves: &'a [Wave],
    pub textbox: Option<&'a Textbox>,
}

impl Wipe {
    fn update(&mut self) {
        self.percent = approach(self.percent, 1.0, DELTA / self.seconds);
    }
}

impl Shared {
    /// Starts what the room's people do by themselves.
    fn start(&self, has_entered: bool, has_talked: impl Fn(usize) -> bool) {
        let stage = self.get();
        let has_theo = stage.theo.as_ref().is_some_and(|theo| !theo.reflected);
        let has_seeker = stage.seeker.is_some();
        let has_badeline = stage.badeline.is_some();
        let is_shaft = stage.room == AWAKE_ROOM;
        drop(stage);
        if has_theo && !has_entered {
            // Added starts the cutscene during the room change. Its coroutine
            // takes control only after the player's first turn in this room.
            self.get().cutscene = Some(Cutscene::Entrance);
            self.spawn(enter_temple(self.clone()));
        }
        if has_seeker {
            self.spawn_early(hatch(self.clone()));
        }
        if has_badeline && is_shaft {
            self.spawn_early(lead_down(self.clone()));
        } else if has_badeline {
            let first = (0..BADELINE_FLAGS.len()).find(|index| !has_talked(*index));
            let first = first.expect("she is here for a talk");
            self.spawn_early(lead_on(self.clone(), first));
        }
    }
}

impl Stage {
    fn find_switches(&mut self, platforms: &Platforms) {
        if self.portal.is_none() {
            return;
        }
        let switches = platforms
            .objects()
            .iter()
            .filter_map(|object| match object {
                Object::DashSwitch(switch) => Some((switch.platform, switch.pressed)),
                _ => None,
            });
        self.switches.extend(switches);
    }

    /// Puts one of the map's entities in the room, if it is of this story.
    fn place(&mut self, entity: &Entity, save: &SaveData, world: &mut World, player: Option<Rect>) {
        let session = save.session();
        let (x, y) = (self.bounds.x as f32, self.bounds.y as f32);
        let at = shifted(entity.position, x, y);
        let area = Rect::new(at.x as i32, at.y as i32, entity.width, entity.height);
        let number = |name: &str| entity.attributes.float(name).unwrap_or(0.0);
        match entity.name.as_str() {
            "npc" => match entity.attributes.text("npc").as_deref() {
                Some("theo_05_entrance") if !session.flag(ENTRANCE_FLAG) => {
                    self.theo = Some(Theo::new(at, false));
                }
                Some("theo_05_inmirror") if !session.flag(THEO_IN_MIRROR_FLAG) => {
                    self.theo = Some(Theo::new(at, true));
                }
                Some("evil_05") => {
                    self.lair = at;
                    let nodes = entity.nodes.iter();
                    self.nodes = nodes.map(|node| shifted(*node, x, y)).collect();
                    let been_to = |room: &str| session.level_flags.contains(room);
                    self.badeline = match self.room.as_str() {
                        AWAKE_ROOM if !been_to(BADELINE_ROOM) => Some(Double::new(at)),
                        BADELINE_ROOM if !been_to(AFTER_BADELINE_ROOM) => {
                            let next = BADELINE_FLAGS.iter().position(|it| !session.flag(it));
                            // She waits where her last talk left her.
                            next.map(|next| {
                                let last = next.checked_sub(1).map(|last| self.nodes[last]);
                                Double::new(last.unwrap_or(at))
                            })
                        }
                        _ => None,
                    };
                }
                _ => {}
            },
            "playerSeeker" => {
                self.seeker = Some(Seeker::new(at));
                self.padding = VOID_PADDING;
                self.actions.push(Action::SetColorGrade(Some(VOID_GRADE)));
            }
            "seekerBarrier" => {
                let platform = world.add_solid(area);
                self.barriers.push(Barrier {
                    area,
                    flash: 0.0,
                    calm: 0.0,
                    platform,
                    flashing: false,
                    calm_timer: 0.0,
                });
                // Solid only while the seeker moves.
                self.set_barriers(world, false);
            }
            "templeBigEyeball" => self.eyeball = Some(Eyeball::new(at)),
            "templeCrackedBlock" => {
                let key = EntityId::new(self.room.clone(), entity.id);
                if session.do_not_load.contains(&key) {
                    return;
                }
                let persistent = entity.attributes.bool("persistent").unwrap_or(false);
                if player.is_some_and(|player| player.overlaps(area)) {
                    self.actions
                        .extend(persistent.then_some(Action::DoNotLoad(key)));
                    return;
                }
                self.blocks.push(CrackedBlock {
                    area,
                    id: entity.id,
                    platform: world.add_solid(area),
                    persistent,
                    broken: false,
                    frame: 0.0,
                });
            }
            "templeEye" => {
                let spot = Rect::new(area.x, area.y, 1, 1);
                let behind = world.solid_at(spot).is_none();
                self.eyes.push(Eye {
                    position: at,
                    behind,
                    pupil: Some(Point::default()),
                    target: Point::default(),
                    blink_timer: self.random.range(1.0, 15.0),
                    animation: Animation::new(if behind {
                        &BACK_LID_OPEN
                    } else {
                        &FRONT_LID_OPEN
                    }),
                });
            }
            "templeMirror" => self.mirrors.push(Mirror {
                area,
                reflection: point(number("reflectX"), number("reflectY")),
            }),
            "templeMirrorPortal" => {
                let area = Rect::new(area.x - 70, area.y + 33, 140, 12);
                let platform = world.add_solid(area);
                world.set_surface_sound(platform, 17);
                self.portal = Some(Portal {
                    position: at,
                    alpha: 0.0,
                    spin: 0.0,
                    warp: 1.0,
                    sparks: Vec::new(),
                    torches: [-90.0, 90.0].map(|x| Torch::new(shifted(at, x, 0.0))),
                    curtain: Curtain {
                        platform,
                        area,
                        animation: Animation::new(&CURTAIN_IDLE),
                        fallen: false,
                        falls: false,
                    },
                    open: false,
                    torches_lit: 0,
                });
                self.sync_curtain(world);
            }
            _ => {}
        }
    }
}
