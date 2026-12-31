//! Golden Ridge's story: Granny in `a-01x`, and Theo, the gondola, the
//! breathing with the feather and the chapter's end in `d-10`. The gates that
//! shut finished side paths in `b-00` are here too.
//!
//! [`GoldenRidge`] is all of this for one room of the A-Side. Make a new one
//! with [`GoldenRidge::load`] whenever a room loads, after its `World` is made.
//! Do nothing with it while the view slides to the next room. After that, on
//! each tick that is neither frozen nor paused:
//!
//! Call [`GoldenRidge::begin_tick`] before the clock. Run
//! [`GoldenRidge::before_player`] before movement, then [`GoldenRidge::update`]
//! after the player and wind. Apply each set of actions in order. Even in
//! a scene the player takes their turn. While [`GoldenRidge::leads_camera`]
//! is true, the view also follows them.
//!
//! The two halves are there because the original moves Granny, Theo and the
//! breathing before the player, and the rest after. While
//! [`GoldenRidge::skipping`] is true, nothing else in the level moves.
//!
//! The level keeps the player, camera, sound and save, and does what each
//! [`Action`] says. It also asks for the [`GoldenRidge::zoom`],
//! [`GoldenRidge::anxiety`], [`GoldenRidge::sky`], [`GoldenRidge::darkness`]
//! and [`GoldenRidge::spotlight`] of the picture.
//!
//! As in the Prologue, `async` functions that [`resume`] steps once a tick
//! stand in for the original's coroutines, so that each takes as many frames.

use std::cell::{RefCell, RefMut};
use std::f32::consts::{FRAC_PI_2, PI};
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use crate::motion::Tour;
use crate::dialog::{
    self, Color, Host, Language, Layout, Metrics, Portrait, SaveField, Text, Textbox,
};
use crate::entities::Effect;
use crate::maps::{self, Entity, Point, Room};
use crate::player::{Facing, Player, State, Vec2, vec2};
use crate::prologue::{Portraits, Zoom};
use crate::runtime::{Once, Routine, DELTA, calc};
use crate::save::{EntityId, Session};
use crate::solids::{Axis, PlatformId, Rect, World};
use crate::triggers::Prompt;

/// The map entities that this module stands for. Of the `npc`s it takes
/// `granny_04_cliffside` and `theo_04_cliffside` alone.
pub const HANDLED: [&str; 3] = ["npc", "gondola", "ridgeGate"];

const GRANNY_FLAGS: [&str; 3] = ["granny_1", "granny_2", "granny_3"];

pub(crate) const WALK_SPEED: f32 = 64.0;
/// How fast Theo walks, and how fast both walk on the gondola.
const THEO_SPEED: f32 = 48.0;

// ---------------------------------------------------------------------------
// What goes in and out
// ---------------------------------------------------------------------------

/// The chapter's words, laid out for a language and a save.
pub struct Texts {
    granny: [Text; 3],
    gondola: Text,
    feather: [String; 5],
}

impl Texts {
    /// `metrics` and `line_height` are those of the language's font.
    pub fn new(
        language: &Language,
        metrics: &dyn Metrics,
        line_height: i32,
        save: Option<SaveField<'_>>,
    ) -> dialog::Result<Texts> {
        let (lines, max_line_width) = Textbox::page_size(line_height);
        let parse = |key: &str| {
            let layout = Layout {
                language,
                metrics,
                max_line_width,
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
            granny: [
                parse("CH4_GRANNY_1")?,
                parse("CH4_GRANNY_2")?,
                parse("CH4_GRANNY_3")?,
            ],
            gondola: parse("CH4_GONDOLA")?,
            feather: std::array::from_fn(|index| {
                let key = format!("CH4_GONDOLA_FEATHER_{}", index + 1);
                language.clean(&key).to_owned()
            }),
        })
    }

    /// A line of [`Breathing::text`].
    pub fn feather(&self, line: usize) -> &str {
        &self.feather[line]
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Input {
    /// Confirm or cancel went down this tick. Either turns the textbox's pages
    /// and puts the photo away. The breathing's lines want confirm.
    pub confirm: bool,
    pub cancel: bool,
    /// A buffered Talk press is live.
    pub talk: bool,
    /// Jump or dash is down, or the player aims up: the feather rises.
    pub breathe: bool,
    /// Top left of the view as it is now.
    pub camera: Point,
    /// Seconds that the level has run, across rooms, counting this tick.
    pub clock: f32,
}

/// A sound that something later stops. One of each plays. Stop them all when
/// the room goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Voice {
    /// The gondola moves, or hangs still in the wind.
    Moving,
    Halted,
    /// The winch at the cliff.
    Winch,
    /// Theo types on his phone.
    PhoneTaps,
}

/// The original's particle types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Particle {
    /// `BadelineOldsite.P_Vanish`
    Vanish,
}

/// Something for the level to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Sounds, screen shake and moved solids, as for entities.
    Effect(Effect),
    StartDummy,
    EndDummy,
    FacePlayer(Facing),
    WalkPlayer(Facing),
    EndWalk,
    EndExactWalk { facing: Facing, snap: Option<i32> },
    PlacePlayer(i32),
    PlayerAnimation(Option<&'static str>),
    StartFrozen,
    Ride(Point),
    StepOff,
    /// Put the view's top left corner here.
    MoveCamera(Point),
    /// Put the view where it belongs for the player, at once.
    SnapCamera,
    StartSound {
        voice: Voice,
        event: &'static str,
        at: Point,
    },
    MoveSound {
        voice: Voice,
        at: Point,
    },
    /// Harmless if it has ended.
    StopSound(Voice),
    /// Cut every sound in `bus:/gameplay_sfx`.
    StopGameplaySounds,
    /// Theo takes a step. It sounds as the player's would on the ground there.
    Footstep(Point),
    /// Change the music without telling the session.
    PlayMusic(&'static str),
    SetMusicParameter(&'static str, f32),
    /// Shake the controller, unless it already shakes harder, or as hard and
    /// for longer.
    Rumble {
        strength: f32,
        seconds: f32,
    },
    /// The wind blows this fast in this tick, whatever its pattern:
    /// `Weather::wind`. It dies down by itself once this no longer comes.
    SetWind(Vec2),
    /// Set or clear this session flag.
    SetFlag(&'static str, bool),
    /// Change the session's colours at once.
    SetColorGrade(Option<&'static str>),
    /// Change them bit by bit, all of it in 1 / `speed` seconds.
    FadeColorGrade {
        grade: &'static str,
        speed: f32,
    },
    /// A white flash over the whole screen.
    Flash,
    /// A ring that distorts the view, growing over `seconds`.
    Burst {
        at: Point,
        seconds: f32,
        radius: (f32, f32),
        strength: f32,
    },
    /// Emit `count` particles within `spread` of `at`, on both sides.
    Particles {
        kind: Particle,
        count: u32,
        at: Point,
        spread: Point,
    },
    /// Collect the berries that follow the player and call
    /// `SaveData::complete_area`. The chapter goes on for now.
    CompleteArea,
    /// The screen is black. Save, and show the chapter's end.
    LeaveChapter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cutscene {
    /// Granny laughs at the mountain, and at the player.
    Granny,
    /// A later talk with her.
    GrannyTalk,
    /// Up to the photo that ends the chapter.
    Gondola,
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

/// Calls `step` each tick with how far `seconds` have come, from 0 up to but
/// not 1. This is the original's usual loop.
async fn over(seconds: f32, mut step: impl FnMut(f32)) {
    let mut progress = 0.0;
    while progress < 1.0 {
        step(progress);
        frame().await;
        progress += DELTA / seconds;
    }
}

/// As [`over`], but each step comes a tick later, and none follows the last.
async fn over_late(seconds: f32, mut step: impl FnMut(f32)) {
    let mut progress = 0.0;
    while progress < 1.0 {
        frame().await;
        step(progress);
        progress += DELTA / seconds;
    }
}

/// A tween, to run beside a script: `step` gets how far it has come, up to 1.
async fn tween(seconds: f32, mut step: impl FnMut(f32)) {
    let mut left = seconds;
    loop {
        left -= DELTA;
        step(1.0 - left.max(0.0) / seconds);
        if left <= 0.0 {
            break;
        }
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

/// `value` changed by `rate` a second for one tick. The original rounds such a
/// sum once, as it stores it. Rounding the product too moves the gondola off
/// by a pixel now and then.
fn gain(value: f32, rate: f32) -> f32 {
    (f64::from(value) + f64::from(rate) * f64::from(DELTA)) as f32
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

/// Goes a little too far, and comes back.
fn back_out(t: f32) -> f32 {
    let t = 1.0 - t;
    1.0 - t * t * (2.70158 * t - 1.70158)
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
}

/// `Monocle.SineWave`. It keeps its angle within four turns, and rounds it.
#[derive(Clone, Copy, Default)]
struct Sine {
    angle: f32,
}

impl Sine {
    fn update(&mut self, frequency: f32) {
        const FOUR_TURNS: f32 = PI * 8.0;
        let step = f64::from(PI * 2.0) * f64::from(frequency) * f64::from(DELTA);
        let angle = (f64::from(self.angle) + step) as f32;
        let turns = f64::from(FOUR_TURNS);
        self.angle = ((f64::from(angle) + turns) % turns) as f32;
    }

    fn value(self) -> f32 {
        f64::from(self.angle).sin() as f32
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
    GRANNY_IDLE: "characters/oldlady/idle", 0.15, run::<12>(0), GRANNY_IDLE;
    GRANNY_LAUGH: "characters/oldlady/laugh", 0.1, run::<4>(0), GRANNY_LAUGH;

    THEO_IDLE: "characters/theo/theo", 0.1, run::<10>(0), THEO_IDLE;
    THEO_WALK: "characters/theo/theo", 0.1, run::<10>(50), THEO_WALK;
    THEO_AT_EDGE: "characters/theo/theo", 0.1, run::<4>(140), THEO_AT_EDGE;
    THEO_FALL: "characters/theo/theo", 0.1, run::<4>(144), THEO_FALL;
    THEO_HIT_GROUND: "characters/theo/theo", 0.1, run::<6>(148);
    THEO_GET_UP: "characters/theo/theo", 0.1, run::<11>(157), THEO_IDLE;
    THEO_PULL: "characters/theo/theo", 0.1, run::<4>(106), THEO_PULL;
    THEO_FALL_OVER: "characters/theo/theo", 0.1, [
        109, 109, 109, 109, 109, 109, 109, 109, 110, 111, 112, 113, 114, 114, 115, 116, 117, 118,
        119, 120, 121, 122, 123,
    ], THEO_IDLE;
    THEO_HOLD_PHONE: "characters/theo/theo", 0.1, run::<8>(124);
    THEO_TAKE_PHOTO: "characters/theo/theo", 0.1, run::<9>(131), THEO_IDLE;
    THEO_COMFORT: "characters/theo/theo", 0.1, run::<5>(168), THEO_COMFORTS;
    THEO_COMFORTS: "characters/theo/theo", 0.1, run::<3>(173), THEO_COMFORTS;
    THEO_LET_GO: "characters/theo/theo", 0.1, [172, 171, 170, 169, 168], THEO_IDLE;
    THEO_USE_PHONE: "characters/theo/theo", 0.1, run::<8>(93), THEO_USE_PHONE;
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

    /// Goes on if the clip already plays. Returns whether the image changes.
    fn play(&mut self, clip: &'static Clip) -> bool {
        if self.plays(clip) {
            return false;
        }
        let before = self.image();
        *self = Animation::new(clip);
        self.image() != before
    }

    /// Returns whether it goes to another image.
    fn update(&mut self) -> bool {
        if self.done {
            return false;
        }
        self.timer += DELTA;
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
                return false;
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

fn rect(hitbox: crate::player::Rect) -> Rect {
    Rect::new(hitbox.x, hitbox.y, hitbox.width, hitbox.height)
}

/// The player at the start of this part of the tick.
#[derive(Clone, Copy)]
struct Body {
    x: f32,
    y: f32,
    hitbox: Rect,
    facing: Facing,
    state: State,
    on_ground: bool,
    wall_left: bool,
    wall_right: bool,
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

// ---------------------------------------------------------------------------
// The cast
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct Granny {
    pub position: Point,
    pub facing: Facing,
    animation: Animation,
    laugh_ready: bool,
    laughter: Laughter,
}

impl Granny {
    pub(crate) fn set_laughing(&mut self, laughing: bool) {
        self.animation.play(if laughing {
            &GRANNY_LAUGH
        } else {
            &GRANNY_IDLE
        });
    }

    pub(crate) fn tick_laughter(&mut self) -> Option<Effect> {
        let sound = self.update();
        self.laughter.update();
        match sound {
            Some(Action::Effect(effect)) => Some(effect),
            _ => None,
        }
    }

    pub(crate) fn new(position: Point) -> Granny {
        Granny {
            position,
            facing: Facing::Left,
            animation: Animation::new(&GRANNY_IDLE),
            laugh_ready: true,
            laughter: Laughter::default(),
        }
    }

    /// The image's bottom centre goes on `position`.
    pub fn image(&self) -> Image {
        self.animation.image()
    }

    pub fn laughs(&self) -> bool {
        self.animation.plays(&GRANNY_LAUGH)
    }

    /// Where to centre each image of `characters/oldlady/ha`, in front of
    /// everything, and which.
    pub fn letters(&self) -> impl Iterator<Item = (Point, usize)> {
        let from = shifted(self.position, 8.0, -4.0);
        self.laughter.letters.iter().map(move |letter| {
            let percent = letter / Laughter::SECONDS;
            let rise = -10.0 - (percent * 13.0).sin() * 4.0 - percent * 16.0;
            let frame = ((letter / Laughter::DELAY) as usize).min(Laughter::FRAMES.len() - 1);
            let at = shifted(from, percent * 60.0, rise);
            (at, Laughter::FRAMES[frame])
        })
    }

    /// Returns the sound of a laugh that starts now.
    fn update(&mut self) -> Option<Action> {
        // The letters go by what she did at the start of the tick.
        self.laughter.enable(self.laughs());
        self.animation.update();
        let starts = self.laughs() && self.animation.frame == 0;
        let sounds = starts && self.laugh_ready;
        self.laugh_ready = !starts;
        sounds.then(|| sound("event:/char/granny/laugh_oneha", self.position))
    }
}

/// Granny's laughter, floating up as letters.
#[derive(Clone, Default)]
struct Laughter {
    enabled: bool,
    timer: f32,
    count: u32,
    /// How long each has floated, in seconds.
    letters: Vec<f32>,
}

impl Laughter {
    const FRAMES: [usize; 16] = [0, 1, 0, 1, 0, 1, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
    const DELAY: f32 = 0.15;
    const SECONDS: f32 = Self::FRAMES.len() as f32 * Self::DELAY;

    fn enable(&mut self, enabled: bool) {
        if enabled && !self.enabled {
            self.timer = 0.0;
            self.count = 0;
        }
        self.enabled = enabled;
    }

    fn update(&mut self) {
        if self.enabled {
            self.timer -= DELTA;
            if self.timer <= 0.0 {
                self.letters.push(0.0);
                self.count = (self.count + 1) % 3;
                self.timer = if self.count == 0 { 1.5 } else { 0.6 };
            }
        }
        self.letters.retain(|age| *age <= Self::SECONDS);
        for age in &mut self.letters {
            *age += DELTA;
        }
    }
}

#[derive(Clone)]
pub struct Theo {
    pub position: Point,
    pub visible: bool,
    /// Negative widths mirror him.
    pub scale: Point,
    /// He falls in front of everything but the darkness. Otherwise he is
    /// behind the player.
    pub in_front: bool,
    animation: Animation,
    /// He lies where he fell, and does not move.
    still: bool,
    types: bool,
}

impl Theo {
    fn new(position: Point) -> Theo {
        Theo {
            position,
            visible: false,
            scale: point(1.0, 1.0),
            in_front: false,
            animation: Animation::new(&THEO_IDLE),
            still: false,
            types: false,
        }
    }

    /// The image's bottom centre goes on `position`.
    pub fn image(&self) -> Image {
        self.animation.image()
    }

    /// Returns the sound that the first image makes.
    fn play(&mut self, clip: &'static Clip) -> Option<Action> {
        let changes = self.animation.play(clip);
        self.sound_of_image().filter(|_| changes)
    }

    fn sound_of_image(&self) -> Option<Action> {
        let frame = self.animation.frame;
        if self.animation.plays(&THEO_WALK) && frame.is_multiple_of(6) {
            Some(Action::Footstep(self.position))
        } else if self.animation.plays(&THEO_PULL) && frame == 0 {
            Some(sound("event:/char/theo/resort_vent_tug", self.position))
        } else {
            None
        }
    }

    fn update(&mut self, actions: &mut Vec<Action>) {
        if !self.still && self.animation.update() {
            actions.extend(self.sound_of_image());
        }
        let types = self.animation.plays(&THEO_USE_PHONE);
        if types && !self.types {
            actions.push(Action::StartSound {
                voice: Voice::PhoneTaps,
                event: "event:/char/theo/phone_taps_loop",
                at: self.position,
            });
        }
        self.types = types;
    }
}

/// Badeline on the gondola. She plays `fallSlow`, faces left, and is in front
/// of everything. She gives off a pale violet red light 8 pixels above her
/// feet, which fades from 20 to 60.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Badeline {
    pub position: Point,
}

/// The middle of her collider, from her feet.
const BADELINE_MIDDLE: f32 = -4.0;

/// The gondola between its two cliffs. All images are in `objects/gondola/`
/// of the gameplay atlas.
///
/// From back to front: [`Gondola::ropes`], in black; `back`; and `cliffsideLeft`
/// with its bottom left on [`Gondola::left_cliff`], and `cliffsideRight`,
/// mirrored, with the middle of its unmirrored left edge on
/// [`Gondola::right_cliff`]. These are all behind everyone. In front of
/// everyone are `front`, `top` and `lever`.
///
/// `back`, `front`, `top` and `lever` hang from `hook`. The point of each that
/// goes there is the middle of its width, 12 pixels from its top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gondola {
    /// The middle of its floor.
    pub position: Point,
    pub start: Point,
    pub destination: Point,
    /// Of `back` and `front`, in radians.
    pub rotation: f32,
    pub rotation_speed: f32,
    /// None if it is parked at its destination, without one.
    pub lever: Option<Lever>,
    platform: Option<PlatformId>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lever {
    /// From where it belongs.
    pub offset: Point,
    pub rotation: f32,
    /// Seconds for which it stays pulled.
    pulled: f32,
    /// It comes off, and flies like this.
    flies: Option<Vec2>,
    /// It no longer leans with the gondola.
    is_loose: bool,
}

impl Lever {
    /// Which image of `lever` to show.
    pub fn frame(&self) -> usize {
        usize::from(self.pulled > 0.0)
    }
}

impl Gondola {
    const WIDTH: i32 = 64;
    const HEIGHT: i32 = 8;
    /// From its floor up to where it hangs.
    const HOOK: f32 = -52.0;

    pub(crate) fn from_entity(entity: &Entity, room: &Room) -> Option<Gondola> {
        let start = in_world(entity.position, room);
        let destination = in_world(*entity.nodes.first()?, room);
        let is_active = entity.attributes.bool("active").unwrap_or(true);
        let position = if is_active { start } else { destination };
        Some(Gondola {
            position,
            start,
            destination,
            rotation: 0.0,
            rotation_speed: 0.0,
            lever: is_active.then(Lever::default),
            platform: None,
        })
    }

    fn load(entity: &Entity, room: &Room, world: &mut World) -> Option<Gondola> {
        let mut gondola = Self::from_entity(entity, room)?;
        let position = gondola.position;
        let (x, y) = (position.x as i32 - Self::WIDTH / 2, position.y as i32);
        let floor = Rect::new(x, y, Self::WIDTH, Self::HEIGHT);
        let platform = world.add_solid(floor);
        world.set_surface_sound(platform, 28);
        if gondola.lever.is_none() {
            // Its roof.
            let roof = world.add_one_way(x, y - 36, Self::WIDTH);
            world.set_surface_sound(roof, 28);
        }
        gondola.platform = Some(platform);
        Some(gondola)
    }

    /// Mirror Temple's room `a-00x` shows it where it arrived. It needs no
    /// updates there: this adds its floor and roof to `world`, and the rest is
    /// to be drawn.
    pub fn parked(room: &Room, world: &mut World) -> Option<Gondola> {
        let gondola = room.entities.iter().find(|it| it.name == "gondola")?;
        Gondola::load(gondola, room, world)
    }

    pub fn hook(&self) -> Point {
        shifted(self.position, 0.0, Self::HOOK)
    }

    pub fn left_cliff(&self) -> Point {
        shifted(self.start, -124.0, 0.0)
    }

    pub fn right_cliff(&self) -> Point {
        shifted(self.destination, 144.0, -104.0)
    }

    /// `top` always lies along the ropes.
    pub fn top_rotation(&self) -> f32 {
        let (x, y) = self.way();
        y.atan2(x)
    }

    /// Two lines, each a pixel thick and drawn again a pixel below.
    pub fn ropes(&self) -> [(Point, Point); 2] {
        let left = shifted(self.left_cliff(), 40.0, -12.0);
        let right = shifted(self.right_cliff(), -40.0, -4.0);
        let (x, y) = (right.x - left.x, right.y - left.y);
        let length = x.hypot(y);
        let (x, y) = (x / length * 6.0, y / length * 6.0);
        let middle = shifted(self.position, 0.0, -55.0);
        [
            (left, shifted(middle, -x, -y)),
            (shifted(middle, x, y), right),
        ]
    }

    fn way(&self) -> (f32, f32) {
        (
            self.destination.x - self.start.x,
            self.destination.y - self.start.y,
        )
    }

    /// The direction from here to the destination.
    fn heading(&self) -> Point {
        let x = self.destination.x - self.position.x;
        let y = self.destination.y - self.position.y;
        let length = x.hypot(y);
        if length == 0.0 {
            Point::default()
        } else {
            point(x / length, y / length)
        }
    }

    /// A place aboard, `x` from the middle and `y` below the hook.
    fn aboard(&self, x: f32, y: f32) -> Point {
        let angle = f64::from(self.rotation + FRAC_PI_2);
        let down = point(angle.cos() as f32, angle.sin() as f32);
        shifted(
            self.hook(),
            down.x * y + down.y * x,
            down.y * y - down.x * x,
        )
    }

    /// Swings back and forth, and slowly comes to rest.
    fn update(&mut self) {
        let mut pull = if sign(self.rotation) == sign(self.rotation_speed) {
            8.0
        } else {
            6.0
        };
        if self.rotation.abs() < 0.5 {
            pull *= 0.5;
        }
        if self.rotation.abs() < 0.25 {
            pull *= 0.5;
        }
        let back = -sign(self.rotation) as f32;
        self.rotation_speed = gain(self.rotation_speed, back * pull);
        self.rotation = gain(self.rotation, self.rotation_speed).clamp(-0.4, 0.4);
        if self.rotation.abs() < 0.02 && self.rotation_speed.abs() < 0.2 {
            self.rotation = 0.0;
            self.rotation_speed = 0.0;
        }
        let Some(lever) = &mut self.lever else {
            return;
        };
        lever.pulled -= DELTA;
        // On the tick that it breaks it leans with the gondola once more.
        if !lever.is_loose {
            lever.rotation = self.rotation;
        }
        if let Some(speed) = &mut lever.flies {
            lever.is_loose = true;
            lever.offset.x = gain(lever.offset.x, speed.x);
            lever.offset.y = gain(lever.offset.y, speed.y);
            lever.rotation = gain(lever.rotation, 2.0);
            speed.y = gain(speed.y, 400.0);
        }
    }

    fn break_lever(&mut self) {
        if let Some(lever) = &mut self.lever {
            lever.flies = Some(vec2(240.0, -130.0));
        }
    }
}

/// What the gondola does, once the lever is pulled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ride {
    Stopped,
    ToCenter,
    InCenter,
    Shaking,
    ToEnd,
}

/// What the view shows behind and before everything on the way up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sky {
    /// Add this to where the map's `windsnow` foreground and both clouds are.
    pub offset: Point,
    /// `bgs/04/bgCloudLoop` and `bgs/04/bgCloud`, once they are there: how far
    /// down they are, in world pixels. Draw them behind the room and in front
    /// of the map's backgrounds. They move with the room and repeat sideways.
    pub clouds: Option<(f32, f32)>,
    /// `bgCloudLoop` repeats up and down too.
    pub clouds_loop: bool,
    /// Opacity of the `windsnow` foreground.
    pub snow: f32,
    /// Opacity of the black between the backdrops and the room.
    pub darkness: f32,
}

impl Sky {
    /// Heights of `bgCloudLoop` and `bgCloud`.
    const CLOUDS: (f32, f32) = (200.0, 29.0);
}

/// Hair that reaches for the player from one side of the view:
/// `ReflectionTentacles`, for which this has the arguments of `Create`. It
/// starts with all of its arms at the first node, and heads for `reaches`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tentacles {
    /// 0 is in front of everything, 1 right behind the gondola, and 2 and 3
    /// far behind.
    pub layer: usize,
    pub nodes: [Point; 2],
    pub reaches: Point,
}

// ---------------------------------------------------------------------------
// The gates
// ---------------------------------------------------------------------------

/// A block that shuts a side path once its berries are collected. One that the
/// player walks in through waits outside the room, and then slides in.
#[derive(Clone)]
pub struct Gate {
    /// Top left corner.
    pub position: Point,
    pub visible: bool,
    /// The atlas image to draw there.
    pub image: &'static str,
    platform: PlatformId,
    /// Where it is on its way to.
    goal: Option<Point>,
}

impl Gate {
    fn load(
        entity: &Entity,
        room: &Room,
        session: &Session,
        player: Option<Rect>,
        world: &mut World,
    ) -> Option<(Gate, bool)> {
        let has_all = |key, found: &dyn Fn(&EntityId) -> bool| {
            let list = entity.attributes.text(key).unwrap_or_default();
            list.split(',').filter(|it| !it.is_empty()).all(|it| {
                let (level, id) = it.split_once(':').unwrap_or_default();
                id.parse().is_ok_and(|id| found(&EntityId::new(level, id)))
            })
        };
        if !has_all("strawberries", &|it| session.strawberries.contains(it))
            || !has_all("keys", &|it| session.do_not_load.contains(it))
        {
            return None;
        }
        let shut = in_world(entity.position, room);
        let place = |at: Point| Rect::new(at.x as i32, at.y as i32, entity.width, entity.height);
        let open = entity.nodes.first().map(|node| in_world(*node, room));
        let open = open.filter(|_| player.is_some_and(|it| it.overlaps(place(shut))));
        let position = open.unwrap_or(shut);
        let platform = world.add_solid(place(position));
        if open.is_some()
            && let Some(solid) = world.platform_mut(platform)
        {
            solid.collidable = false;
        }
        let gate = Gate {
            position,
            visible: open.is_none(),
            image: if entity.attributes.bool("ridge").unwrap_or(true) {
                "objects/ridgeGate"
            } else {
                "objects/farewellGate"
            },
            platform,
            goal: open.map(|_| shut),
        };
        Some((gate, open.is_some()))
    }

    /// Moves to its goal, first sideways and then up or down.
    fn slide(&mut self, world: &mut World, actions: &mut Vec<Action>) {
        let Some(goal) = self.goal.take() else {
            return;
        };
        for (axis, goal) in [(Axis::X, goal.x), (Axis::Y, goal.y)] {
            let Some(solid) = world.platform(self.platform) else {
                return;
            };
            let from = solid.rect;
            let corner = [from.x, from.y][axis as usize] as f32;
            let amount = goal - (corner + solid.remainder[axis as usize]);
            // The player is not one of the world's actors, so nobody is crushed.
            let crushed = world.move_platform(self.platform, axis, amount, amount / DELTA, &mut []);
            debug_assert!(crushed.is_empty());
            let Some(solid) = world.platform(self.platform) else {
                return;
            };
            if solid.rect != from {
                let [x, y] = solid.lift_speed;
                actions.push(Action::Effect(Effect::BlockMoved {
                    id: self.platform,
                    from,
                    to: solid.rect,
                    lift_speed: (x, y),
                }));
            }
            self.position = point(solid.rect.x as f32, solid.rect.y as f32);
        }
        // A player who jumps off it later gets nothing from it.
        if let Some(solid) = world.platform_mut(self.platform) {
            solid.lift_speed = [0.0; 2];
        }
    }
}

/// The gate shuts behind the player.
async fn shut_gate(stage: Shared, index: usize) {
    let (from, goal) = {
        let stage = &mut *stage.get();
        let gate = &mut stage.gates[index];
        gate.visible = true;
        stage.solids_to_wake.push(gate.platform);
        let goal = gate.goal.take().unwrap_or(gate.position);
        (gate.position, goal)
    };
    wait(0.25).await;
    stage.sound("event:/game/04_cliffside/stone_blockade", from);
    wait(0.25).await;
    frame().await;
    tween(1.0, |progress| {
        let at = lerp_point(from, goal, cube_out(progress));
        stage.get().gates[index].goal = Some(at);
    })
    .await;
}

// ---------------------------------------------------------------------------
// Pictures over the screen
// ---------------------------------------------------------------------------

/// The photo at the end, `selfieGondola` of the portraits' atlas, on the
/// 1920x1080 screen that text is laid out on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Selfie {
    /// Middle of the photo.
    pub position: Point,
    pub rotation: f32,
    waits: bool,
    /// Seconds for which it has waited for a button.
    timer: f32,
}

impl Selfie {
    /// The photo is square.
    const SIZE: f32 = 800.0;

    /// Where to centre `textboxbutton`, once the photo waits for a button.
    pub fn button(&self) -> Option<Point> {
        let corner = Self::SIZE / 2.0;
        self.waits.then(|| {
            shifted(
                self.position,
                corner + 40.0,
                corner + if self.timer % 1.0 < 0.25 { 6.0 } else { 0.0 },
            )
        })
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
    /// Close in on the middle of the view. Without it, fade.
    is_spotlight: bool,
    /// Came this tick, so it first moves on the next.
    fresh: bool,
}

impl Wipe {
    fn opacity(self) -> f32 {
        match (self.is_spotlight, self.closing) {
            (true, _) => 0.0,
            (false, true) => cube_out(self.percent),
            (false, false) => 1.0 - cube_in(self.percent),
        }
    }

    /// It closes fast, holds a circle, and closes fast again.
    fn spotlight(self) -> Option<Spotlight> {
        // The chapter asks for a circle 120 larger than usual.
        const HELD: f32 = 288.0 + 120.0;
        let open = 1.0 - self.percent;
        let radius = if open < 0.2 {
            cube_in_out(open / 0.2) * HELD
        } else if open < 0.8 {
            HELD
        } else {
            lerp(HELD, 1920.0, (open - 0.8) / 0.2)
        };
        self.is_spotlight.then_some(Spotlight {
            focus: point(160.0, 90.0),
            radius,
        })
    }

    fn update(&mut self) {
        if !std::mem::take(&mut self.fresh) {
            self.percent = approach(self.percent, 1.0, DELTA / self.seconds);
        }
    }
}

fn sound(event: &'static str, position: Point) -> Action {
    Action::Effect(Effect::Sound {
        event,
        position,
        parameters: Vec::new(),
    })
}

fn in_world(at: Point, room: &Room) -> Point {
    shifted(at, room.bounds.x as f32, room.bounds.y as f32)
}

// ---------------------------------------------------------------------------
// Breathing
// ---------------------------------------------------------------------------

/// The feather that the player keeps in the air with their breath. It is over
/// the whole picture, on the 1920x1080 screen that text is laid out on. The
/// names are those of Reflection's, which the player cannot win.
#[derive(Clone)]
pub struct Breathing {
    /// Opacity of the black behind it all.
    pub darkness: f32,
    pub feather_alpha: f32,
    /// Opacity of the box, and whether to draw its edge in full or at 0.6.
    pub box_alpha: f32,
    pub is_inside: bool,
    /// Opacity of the specks, twice what the original draws them at.
    pub speck_alpha: f32,
    /// The top middle of `feather/feather`.
    pub feather_position: Point,
    pub feather_rotation: f32,
    /// Play all four images of the feather at 0.1 seconds each, not the first
    /// alone.
    pub flutters: bool,
    /// The box's middle, from that of the screen, and half its height.
    pub box_y: f32,
    pub box_half_height: f32,
    /// How fast the specks fall. They rise below zero.
    pub speck_speed: f32,
    /// How fast the smoke of the feather trails.
    pub trail_speed: f32,
    /// Which of [`Texts::feather`] to show centred at (960, 920), and its
    /// opacity. Show `textboxbutton` beside it once that is 1.
    pub text: Option<usize>,
    pub text_alpha: f32,
    /// Seconds since it came.
    pub timer: f32,

    feather: f32,
    speed: f32,
    multiplier: f32,
    /// Seconds for which the feather was held in the box.
    held: f32,
    inside: f32,
    /// The box is there, and moves by its own wave.
    boxed: bool,
    completed: bool,
    box_wave: Sine,
    wave: Sine,
}

const SCREEN_CENTER: Point = point(960.0, 540.0);

impl Breathing {
    /// How long to hold the feather.
    const SECONDS: f32 = 30.0;
    /// The feather's image hangs this far above the point it stands for.
    const FEATHER_OFFSET: f32 = -128.0;

    fn new() -> Breathing {
        Breathing {
            darkness: 0.0,
            feather_alpha: 0.0,
            box_alpha: 0.0,
            is_inside: true,
            speck_alpha: 0.0,
            feather_position: shifted(SCREEN_CENTER, 0.0, Self::FEATHER_OFFSET),
            feather_rotation: 0.0,
            flutters: false,
            box_y: 0.0,
            box_half_height: 160.0,
            speck_speed: 120.0,
            trail_speed: 0.0,
            text: None,
            text_alpha: 0.0,
            timer: 0.0,
            feather: 0.0,
            speed: 0.0,
            multiplier: 1.0,
            held: 0.0,
            inside: 1.0,
            boxed: false,
            completed: false,
            box_wave: Sine::default(),
            wave: Sine::default(),
        }
    }

    /// Seconds for which the player has held the feather in the box, how far
    /// it is from the middle of the screen, and how fast it moves.
    pub fn progress(&self) -> (f32, f32, f32) {
        (self.held, self.feather, self.speed)
    }

    /// One tick of the player's breath.
    fn breathe(&mut self, up: bool) {
        const STRENGTH: f32 = 280.0;
        const REACH: f32 = 450.0;
        let percent = self.held / Self::SECONDS;
        let side = if up { -1.0 } else { 1.0 };
        if self.feather * side < REACH {
            self.speed = gain(self.speed, side * STRENGTH);
        }
        self.speed = self.speed.clamp(-200.0, 200.0);
        // The second half has the wrong sign in the original too, so a feather
        // that has come to rest starts to rise only after a moment.
        let stops =
            self.feather > REACH && self.speed > 0.0 || self.feather < REACH && self.speed < 0.0;
        if self.multiplier == 0.0 && stops {
            self.speed = 0.0;
        }
        self.speck_speed = gain(self.speck_speed, side * 2800.0).clamp(-1600.0, 120.0);
        let stuck =
            self.feather < -REACH && self.speed < 0.0 || self.feather > REACH && self.speed > 0.0;
        let free = if stuck { 0.0 } else { 1.0 };
        self.multiplier = approach(self.multiplier, free, DELTA * 4.0);
        let height = 160.0 - 60.0 * percent;
        self.box_half_height = approach(self.box_half_height, height, DELTA * 16.0);
        let moved = f64::from(self.speed) * f64::from(self.multiplier) * f64::from(DELTA);
        self.feather = (f64::from(self.feather) + moved) as f32;
        if self.boxed {
            self.box_y = -self.box_wave.value() * 300.0 * (1.0 - cube_in(percent));
            let (top, bottom) = (
                self.box_y - self.box_half_height,
                self.box_y + self.box_half_height,
            );
            if self.feather > top && self.feather < bottom {
                self.inside += DELTA;
                if self.inside > 0.2 {
                    self.held += DELTA;
                }
            } else {
                if self.inside > 0.2 {
                    self.held = (self.held - 0.5).max(0.0);
                }
                if self.held > 0.0 {
                    self.held = gain(self.held, -0.5);
                }
                self.inside = 0.0;
            }
        }
        self.is_inside = self.inside > 0.2;
        let dark = 0.65 + (percent / 0.8).min(1.0) * 0.35;
        self.darkness = approach(self.darkness, dark, DELTA);
        self.feather_position = shifted(SCREEN_CENTER, 0.0, self.feather + Self::FEATHER_OFFSET);
        self.flutters = self.boxed && self.inside <= 0.0;
        self.speck_alpha = approach(self.speck_alpha, 1.0, DELTA);
    }

    /// How hard the controller shakes for what [`Breathing::breathe`] did, for
    /// how much had been held before.
    fn unease(&self, percent: f32) -> f32 {
        match (self.boxed, self.inside > 0.0) {
            (false, _) => 0.2,
            (true, true) => 0.3 * (1.0 - percent),
            (true, false) => 0.5 * (1.0 - percent),
        }
    }
}

impl Shared {
    /// Another stage like this one, not another way to it as a clone is.
    fn copy(&self) -> Shared {
        Shared(Rc::new(RefCell::new(Stage::clone(&self.0.borrow()))))
    }

    fn breath<T>(&self, change: impl FnOnce(&mut Breathing) -> T) -> T {
        change(self.get().breathing.as_mut().expect("the feather is there"))
    }

    fn step_breathing(&self) {
        if self.get().breathing.is_none() {
            return;
        }
        self.breath(|it| {
            it.timer += DELTA;
            it.trail_speed = approach(it.trail_speed, it.speed, DELTA * 200.0 * 8.0);
            it.feather_rotation = it.wave.value() * 0.25 + 0.1;
        });
        // The routine looks at the waves before they move on. The box's own
        // routine and wave each start on the tick after they come.
        let count = self.get().breath_scripts.len();
        self.run(|stage| &mut stage.breath_scripts, 0..1);
        let had_box = self.breath(|it| {
            it.wave.update(0.25);
            it.boxed
        });
        self.run(|stage| &mut stage.breath_scripts, 1..count);
        if had_box {
            self.breath(|it| it.box_wave.update(0.12));
        }
    }
}

async fn play_breathing(stage: Shared) {
    over_late(1.0, |progress| {
        stage.breath(|it| it.darkness = progress.min(1.0) * 0.65);
    })
    .await;
    nested(show_line(&stage, 0)).await;
    nested(async {
        let mut alpha = 0.0;
        while alpha < 1.0 {
            alpha += DELTA;
            stage.breath(|it| it.feather_alpha = alpha);
            frame().await;
        }
        stage.breath(|it| it.feather_alpha = 1.0);
    })
    .await;
    for line in 1..5 {
        nested(show_line(&stage, line)).await;
    }
    let shows_box = Box::pin(show_box(stage.clone()));
    stage.get().breath_scripts.push(Some(shows_box));
    while stage.breath(|it| it.held) < Breathing::SECONDS {
        let up = stage.get().input.breathe;
        let percent = stage.breath(|it| it.held) / Breathing::SECONDS;
        stage.act(Action::SetMusicParameter("calm", percent));
        stage.act(Action::SetMusicParameter("gondola_idle", percent));
        let unease = stage.breath(|it| {
            it.breathe(up);
            it.unease(percent)
        });
        if let Some(rumbler) = &mut stage.get().rumbler {
            rumbler.0 = unease;
        }
        frame().await;
    }
    stage.breath(|it| it.darkness = 1.0);
    stage.next_tick(|stage| stage.rumbler = None);
    while stage.breath(|it| it.box_alpha) > 0.0 {
        frame().await;
        stage.breath(|it| {
            it.box_alpha -= DELTA;
            it.speck_alpha = it.box_alpha;
        });
    }
    stage.breath(|it| it.speck_alpha = 0.0);
    wait(2.0).await;
    while stage.breath(|it| it.feather_alpha) > 0.0 {
        frame().await;
        stage.breath(|it| it.feather_alpha -= DELTA);
    }
    wait(1.0).await;
    stage.breath(|it| it.completed = true);
    while stage.breath(|it| it.darkness) > 0.0 {
        frame().await;
        stage.breath(|it| it.darkness -= DELTA);
    }
    stage.next_tick(|stage| stage.breathing = None);
}

async fn show_line(stage: &Shared, line: usize) {
    nested(fade_line(stage, 0.0)).await;
    stage.breath(|it| it.text = Some(line));
    wait(0.1).await;
    nested(fade_line(stage, 1.0)).await;
    while !stage.get().input.confirm {
        frame().await;
    }
    nested(fade_line(stage, 0.0)).await;
}

async fn fade_line(stage: &Shared, to: f32) {
    let from = stage.breath(|it| it.text_alpha);
    if from != to {
        over_late(0.25, |progress| {
            stage.breath(|it| it.text_alpha = lerp(from, to, progress));
        })
        .await;
        stage.breath(|it| it.text_alpha = to);
    }
}

async fn show_box(stage: Shared) {
    wait(5.0).await;
    while stage.breath(|it| it.feather).abs() > 300.0 {
        frame().await;
    }
    stage.breath(|it| it.boxed = true);
    while stage.breath(|it| it.box_alpha) < 1.0 {
        stage.breath(|it| it.box_alpha += DELTA);
        frame().await;
    }
    stage.breath(|it| it.box_alpha = 1.0);
}

// ---------------------------------------------------------------------------
// The stage
// ---------------------------------------------------------------------------

/// What a `{trigger}` in a text stands for.
#[derive(Clone, Copy)]
enum Cue {
    Laugh,
    StopLaughing,
    Beat,
    ZoomIn,
    TurnAround,
    Approach,
    WalkPast,

    TheoEnters,
    CheckOnTheo,
    TheoGetsUp,
    LookAtLever,
    PullLever,
    Pause,
    ReachCenter,
    TakeSelfie,
    PlayerWanders,
    LeverSnaps,
    DarknessComes,
    DarknessGrows,
    BreathStops,
    Breathe,
    Ascend,
    TheoTakesPhone,
    FaceTheo,
}

const GRANNY_CUES: [Cue; 7] = [
    Cue::Laugh,
    Cue::StopLaughing,
    Cue::Beat,
    Cue::ZoomIn,
    Cue::TurnAround,
    Cue::Approach,
    Cue::WalkPast,
];

const GONDOLA_CUES: [Cue; 18] = [
    Cue::TheoEnters,
    Cue::CheckOnTheo,
    Cue::TheoGetsUp,
    Cue::LookAtLever,
    Cue::PullLever,
    Cue::Pause,
    Cue::ReachCenter,
    Cue::TakeSelfie,
    Cue::PlayerWanders,
    Cue::LeverSnaps,
    Cue::DarknessComes,
    Cue::DarknessGrows,
    Cue::BreathStops,
    Cue::Breathe,
    Cue::Ascend,
    Cue::Pause,
    Cue::TheoTakesPhone,
    Cue::FaceTheo,
];

/// Where the player can talk to Granny.
#[derive(Clone, Default)]
struct Talker {
    enabled: bool,
    hover_time: f32,
    cooldown: f32,
    hovered: bool,
    lit: bool,
}

impl Talker {
    /// Returns whether the player starts to talk to someone who stands `at`.
    /// `shows` is whether the prompt is on screen, which keeps its look while a
    /// scene hides it.
    fn update(&mut self, at: Point, body: Body, talk: bool, shows: bool) -> bool {
        let area = Rect::new(at.x as i32 - 20, at.y as i32 - 16, 40, 16);
        let distance = at.x - body.x;
        self.hovered = self.enabled
            && body.state == State::Normal
            && body.hitbox.overlaps(area)
            && body.on_ground
            && body.y < area.bottom() as f32 + 4.0
            && (distance.abs() <= 16.0 || body.facing.sign() == sign(distance));
        if !self.hovered {
            if shows {
                self.hover_time = 0.0;
            }
            return false;
        }
        self.hover_time += DELTA;
        let talks = talk && self.cooldown <= 0.0;
        if talks {
            self.cooldown = 0.1;
        }
        self.cooldown -= DELTA;
        talks
    }
}

/// A change that the original makes as the next tick starts, when it lets new
/// things into the level and old ones out.
type Change = Once<Box<dyn FnOnce(&mut Stage)>>;

/// Everything the scripts share.
#[derive(Clone)]
struct Stage {
    texts: Rc<Texts>,
    bounds: maps::Rect,
    flags: [bool; 3],
    input: Input,
    camera: Point,

    body: Option<Body>,
    leads_camera: bool,

    granny: Option<Granny>,
    talker: Option<Talker>,
    /// Granny has not seen the player yet.
    granny_waits: bool,
    theo: Option<Theo>,
    theo_waits: bool,
    badeline: Option<Badeline>,
    gondola: Option<Gondola>,
    ride: Ride,
    /// How much of the way the gondola has come, and how fast it goes.
    percent: f32,
    speed: f32,
    /// The gondola carries both, each this far from its middle.
    holds: bool,
    theo_x: f32,
    player_x: f32,
    shake_timer: f32,
    /// Which of [`Voice::Moving`] and [`Voice::Halted`] sounds.
    loops: Option<Voice>,
    sky: Sky,
    tentacles: Vec<Tentacles>,
    /// How hard the controller should shake, and how hard it does.
    rumbler: Option<(f32, f32)>,
    /// How anxious the player is, its flicker, and how much the screen warps.
    unease: f32,
    flicker: f32,
    anxiety: f32,
    breathing: Option<Breathing>,
    selfie: Option<Selfie>,

    gates: Vec<Gate>,
    /// Solids that turn solid at the end of this tick.
    solids_to_wake: Vec<PlatformId>,

    cutscene: Option<Cutscene>,
    /// The scene whose script starts after the player's move.
    starts: Option<Cutscene>,
    textbox: Option<Textbox>,
    /// The textbox joins the level on the next tick.
    opens_textbox: bool,
    cues: &'static [Cue],
    zoom: Zoom,
    wipe: Option<Wipe>,
    leaving: bool,

    random: Random,
    actions: Vec<Action>,
    changes: Vec<Change>,
    /// Each runs once a tick, in order: Granny's talk before the player, the
    /// scenes after, and what moves solids last. An empty place has ended.
    early: Vec<Option<Script>>,
    late: Vec<Option<Script>>,
    movers: Vec<Option<Script>>,
    /// The breathing itself, and then its box.
    breath_scripts: Vec<Option<Script>>,
}

impl Stage {
    fn look(&mut self, player: &Player, world: &World) {
        let at = player.place();
        let hitbox = rect(player.hitbox());
        self.body = Some(Body {
            x: at.x,
            y: at.y,
            hitbox,
            facing: player.facing,
            state: player.state(),
            on_ground: world.ground_below(hitbox, 1, true).is_some(),
            wall_left: world.solid_at(hitbox.offset(-1, 0)).is_some(),
            wall_right: world.solid_at(hitbox.offset(1, 0)).is_some(),
        });
    }

    fn start(&mut self, scene: Cutscene) {
        self.cutscene = Some(scene);
        self.starts = Some(scene);
    }

    /// Returns whether the player starts to talk to her.
    fn update_granny(&mut self) -> bool {
        let (Some(granny), Some(body)) = (&mut self.granny, self.body) else {
            return false;
        };
        if self.granny_waits && body.state != State::Dead && body.x > granny.position.x - 40.0 {
            self.granny_waits = false;
            if let Some(talker) = &mut self.talker {
                talker.enabled = true;
            }
            self.changes.push(Once(Some(Box::new(|stage| {
                stage.start(Cutscene::Granny);
            }))));
        }
        self.actions.extend(granny.update());
        // The prompt keeps its look while a scene hides it.
        let shows = !matches!(body.state, State::Dummy | State::Dead) && self.textbox.is_none();
        let Some(talker) = &mut self.talker else {
            return false;
        };
        let talks = talker.update(granny.position, body, self.input.talk, shows);
        let lit = talker.hovered && talker.hover_time > 0.1;
        if shows && lit != std::mem::replace(&mut talker.lit, lit) {
            let event = if lit {
                "event:/ui/game/hotspot_main_in"
            } else {
                "event:/ui/game/hotspot_main_out"
            };
            self.actions.push(sound(event, Point::default()));
        }
        talks
    }

    fn update_theo(&mut self) {
        if let Some(theo) = &mut self.theo {
            theo.update(&mut self.actions);
        }
        let (Some(gondola), Some(body)) = (&self.gondola, self.body) else {
            return;
        };
        let edge = gondola.position.x - Gondola::WIDTH as f32 / 2.0 - 16.0;
        if self.theo_waits && body.state != State::Dead && body.x > edge {
            self.theo_waits = false;
            self.changes.push(Once(Some(Box::new(|stage| {
                stage.start(Cutscene::Gondola);
                stage.actions.push(Action::CompleteArea);
            }))));
        }
    }

    /// What the gondola's scene does each tick, whatever its script waits for.
    fn update_ride(&mut self) {
        if calc::scene_interval(self.input.clock, DELTA, 0.05) {
            self.flicker = self.random.next() * 0.1;
        }
        self.anxiety = self.unease * 0.2 + self.flicker * self.unease;
        let Some(gondola) = self.gondola else {
            return;
        };
        if let Some(voice) = self.loops {
            let at = gondola.position;
            self.actions.push(Action::MoveSound { voice, at });
        }
        match self.ride {
            Ride::Stopped => {}
            Ride::ToCenter => {
                self.move_gondola(0.5);
                if self.percent >= 0.5 {
                    self.ride = Ride::InCenter;
                }
            }
            Ride::InCenter => {
                // It hangs still, and the sky moves instead.
                let heading = gondola.heading();
                self.sky.offset.x = gain(self.sky.offset.x, heading.x * self.speed);
                self.sky.offset.y = gain(self.sky.offset.y, heading.y * self.speed);
                self.sky.clouds_loop = true;
            }
            Ride::Shaking => {
                self.actions.push(Action::SetWind(vec2(-400.0, 0.0)));
                let gondola = self.gondola.as_mut().expect("it is there");
                let is_back = gondola.rotation == 0.0 || gondola.rotation < -0.25;
                if self.shake_timer <= 0.0 && is_back {
                    self.shake_timer = 1.0;
                    gondola.rotation_speed = 0.5;
                }
                self.shake_timer -= DELTA;
            }
            Ride::ToEnd => {
                self.move_gondola(1.0);
                if self.percent >= 1.0 {
                    self.ride = Ride::Stopped;
                }
            }
        }
        if let Some((_, bottom)) = self.sky.clouds
            && self.camera.y + 180.0 < bottom
        {
            self.sky.clouds_loop = true;
        }
        let Some(gondola) = self.gondola.filter(|_| self.holds) else {
            return;
        };
        if let Some(theo) = &mut self.theo {
            theo.position = gondola.aboard(self.theo_x, 52.0);
        }
        self.actions.push(Action::Ride(gondola.aboard(self.player_x, 52.0)));
        if let Some(badeline) = &mut self.badeline {
            badeline.position = gondola.aboard(-24.0, 20.0);
        }
    }

    fn move_gondola(&mut self, percent: f32) {
        let gondola = self.gondola.as_mut().expect("it moves");
        let (x, y) = gondola.way();
        let length = x.hypot(y);
        self.speed = approach(self.speed, 64.0, 120.0 * DELTA);
        // Rounded once, as in `gain`.
        let step = f64::from(self.speed) / f64::from(length) * f64::from(DELTA);
        self.percent = approach(self.percent, percent, step as f32);
        let start = gondola.start;
        gondola.position = point(
            (start.x + x * self.percent).floor(),
            (start.y + y * self.percent).floor(),
        );
        let view = shifted(gondola.position, -160.0, -120.0);
        self.move_camera(view);
    }

    fn move_camera(&mut self, to: Point) {
        self.camera = to;
        self.actions.push(Action::MoveCamera(to));
    }

    /// What comes after the scenes.
    fn update_rest(&mut self) {
        if let Some((goal, now)) = &mut self.rumbler {
            *now = approach(*now, *goal, 2.0 * DELTA);
            if *now > 0.0 {
                self.actions.push(Action::Rumble {
                    strength: *now * 0.25,
                    seconds: 0.05,
                });
            }
        }
        if let Some(selfie) = self.selfie.as_mut().filter(|it| it.waits) {
            selfie.timer += DELTA;
        }
    }

    /// What closes each tick.
    fn finish(&mut self, world: &mut World) -> Vec<Action> {
        for id in self.solids_to_wake.drain(..) {
            if let Some(solid) = world.platform_mut(id) {
                solid.collidable = true;
            }
        }
        for gate in &mut self.gates {
            gate.slide(world, &mut self.actions);
        }
        if let Some(gondola) = &self.gondola
            && let Some(platform) = gondola.platform
            && let Some(solid) = world.platform_mut(platform)
        {
            // It carries nobody by itself: the scene does.
            solid.rect.x = gondola.position.x as i32 - Gondola::WIDTH / 2;
            solid.rect.y = gondola.position.y as i32;
        }
        if let Some(wipe) = &mut self.wipe {
            wipe.update();
        }
        std::mem::take(&mut self.actions)
    }
}

/// A script's way to the stage. Never hold a borrow over an `await`.
#[derive(Clone)]
struct Shared(Rc<RefCell<Stage>>);

impl Shared {
    fn get(&self) -> RefMut<'_, Stage> {
        self.0.borrow_mut()
    }

    /// Runs some of a list of scripts once. Scripts may add to the list, and
    /// what they add waits for the next tick.
    fn run(
        &self,
        list: fn(&mut Stage) -> &mut Vec<Option<Script>>,
        places: std::ops::Range<usize>,
    ) {
        let end = places.end.min(list(&mut self.get()).len());
        for index in places.start..end {
            let script = list(&mut self.get()).get_mut(index).and_then(Option::take);
            if let Some(mut script) = script
                && !resume(&mut script)
                // The script may have ended the scene, and with it the list.
                && let Some(place) = list(&mut self.get()).get_mut(index)
            {
                *place = Some(script);
            }
        }
    }

    /// Runs a script beside the scene's own, from the next tick on.
    fn spawn(&self, script: impl Future<Output = ()> + 'static) {
        self.get().late.push(Some(Box::pin(script)));
    }

    fn next_tick(&self, change: impl FnOnce(&mut Stage) + 'static) {
        self.get().changes.push(Once(Some(Box::new(change))));
    }

    fn act(&self, action: Action) {
        self.get().actions.push(action);
    }

    fn sound(&self, event: &'static str, at: Point) {
        self.act(sound(event, at));
    }

    fn shake(&self, direction: (f32, f32)) {
        self.act(Action::Effect(Effect::Shake {
            direction,
            seconds: 0.3,
        }));
    }

    fn rumble(&self, strength: f32, seconds: f32) {
        self.act(Action::Rumble { strength, seconds });
    }

    // The cast

    fn body(&self) -> Body {
        self.get().body.expect("scripts run after the first look")
    }

    fn face(&self, facing: Facing) {
        self.act(Action::FacePlayer(facing));
    }

    fn granny<T>(&self, change: impl FnOnce(&mut Granny) -> T) -> T {
        change(self.get().granny.as_mut().expect("the script has Granny"))
    }

    fn theo<T>(&self, change: impl FnOnce(&mut Theo) -> T) -> T {
        change(self.get().theo.as_mut().expect("the script has Theo"))
    }

    fn theo_plays(&self, clip: &'static Clip) {
        let sound = self.theo(|theo| theo.play(clip));
        self.get().actions.extend(sound);
    }

    fn theo_at(&self) -> Point {
        self.theo(|theo| theo.position)
    }

    fn gondola<T>(&self, change: impl FnOnce(&mut Gondola) -> T) -> T {
        change(self.get().gondola.as_mut().expect("the script has it"))
    }

    fn gondola_at(&self) -> Point {
        self.gondola(|gondola| gondola.position)
    }

    fn start_loop(&self, voice: Voice, event: &'static str) {
        let at = self.gondola_at();
        self.get().loops = Some(voice);
        self.act(Action::StartSound { voice, event, at });
    }

    // Walking

    /// Stop the walk within four pixels and let friction slow the player.
    async fn walk_to(&self, x: f32) {
        self.act(Action::StartDummy);
        let offset = || x - self.body().x;
        if offset().abs() <= 4.0 {
            return;
        }
        let side = sign(offset());
        let facing = facing(side);
        self.face(facing);
        while offset().abs() > 4.0 && !self.body().wall(side) {
            self.act(Action::WalkPlayer(facing));
            frame().await;
        }
        self.act(Action::EndWalk);
    }

    /// Stop at once on reaching a wall or the target. Snap only if crossed.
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
            self.act(Action::WalkPlayer(facing));
            frame().await;
        };
        self.act(Action::EndExactWalk { facing, snap });
    }

    async fn walk_aboard(&self, x: f32) {
        self.act(Action::PlayerAnimation(Some("walk")));
        let from = self.get().player_x;
        self.face(facing(sign(x - from)));
        while self.get().player_x != x {
            {
                let stage = &mut *self.get();
                stage.player_x = approach(stage.player_x, x, THEO_SPEED * DELTA);
            }
            frame().await;
        }
        self.act(Action::PlayerAnimation(Some("idle")));
    }

    async fn theo_walks_aboard(&self, x: f32, turns: bool) {
        self.theo_plays(&THEO_WALK);
        if turns {
            let side = sign(x - self.get().theo_x);
            self.theo(|theo| theo.scale.x = side as f32);
        }
        while self.get().theo_x != x {
            {
                let stage = &mut *self.get();
                stage.theo_x = approach(stage.theo_x, x, THEO_SPEED * DELTA);
            }
            frame().await;
        }
        self.theo_plays(&THEO_IDLE);
    }

    async fn theo_walks_to(&self, target: Point) {
        let side = sign(target.x - self.theo_at().x);
        if side != 0 {
            self.theo(|theo| theo.scale.x = side as f32);
        }
        self.theo_plays(&THEO_WALK);
        let mut speed = 0.0;
        while self.theo_at() != target {
            speed = approach(speed, THEO_SPEED, 160.0 * DELTA);
            self.theo(|theo| {
                theo.position = approach_point(theo.position, target, speed * DELTA);
            });
            frame().await;
        }
        self.theo_plays(&THEO_IDLE);
        frame().await;
    }

    // The view

    /// The focus jumps, which does not show while nothing is zoomed.
    async fn zoom_to(&self, x: f32, y: f32) {
        self.get().zoom.focus = point(x, y);
        self.ease_zoom(2.0).await;
        self.get().zoom.factor = 2.0;
    }

    async fn zoom_back(&self) {
        self.ease_zoom(1.0).await;
        self.get().zoom = Zoom::default();
    }

    /// Every zoom of the chapter takes half a second.
    async fn ease_zoom(&self, to: f32) {
        let from = self.get().zoom.factor;
        over(0.5, |progress| {
            self.get().zoom.factor = lerp(from, to, sine_in_out(progress));
        })
        .await;
    }

    async fn pan_to(&self, to: Point, seconds: f32, ease: fn(f32) -> f32) {
        let from = self.get().camera;
        over_late(seconds, |progress| {
            let at = lerp_point(from, to, ease(progress.min(1.0)));
            self.get().move_camera(at);
        })
        .await;
    }

    fn start_wipe(&self, seconds: f32, closing: bool, is_spotlight: bool, fresh: bool) {
        self.get().wipe = Some(Wipe {
            percent: 0.0,
            seconds,
            closing,
            is_spotlight,
            fresh,
        });
    }

    async fn wipe_done(&self) {
        while self.get().wipe.is_some_and(|wipe| wipe.percent < 1.0) {
            frame().await;
        }
    }

    // Words

    /// Shows a text, and runs `cues` at its triggers.
    async fn say(&self, text: Text, cues: &'static [Cue]) {
        self.get().opens_textbox = true;
        self.next_tick(move |stage| {
            stage.textbox = Some(Textbox::new(text));
            stage.cues = cues;
            stage.opens_textbox = false;
        });
        let is_open = || {
            let stage = self.get();
            stage.opens_textbox || stage.textbox.as_ref().is_some_and(Textbox::is_open)
        };
        while is_open() {
            frame().await;
        }
        self.get().textbox = None;
    }
}

// ---------------------------------------------------------------------------
// Granny
// ---------------------------------------------------------------------------

async fn meet_granny(stage: Shared) {
    stage.act(Action::StartDummy);
    stage.get().leads_camera = true;
    let granny = stage.granny(|granny| granny.position);
    nested(stage.walk_to(granny.x - 30.0)).await;
    stage.face(Facing::Right);
    let text = stage.get().texts.granny[0].clone();
    nested(stage.say(text, &GRANNY_CUES)).await;
    nested(stage.zoom_back()).await;
    end_meeting(&stage, false);
}

fn end_meeting(stage: &Shared, skipped: bool) {
    let x = stage.granny(|granny| {
        granny.animation.play(&GRANNY_LAUGH);
        granny.position.x as i32 + 30
    });
    stage.act(Action::PlacePlayer(x));
    stage.act(Action::SetFlag(GRANNY_FLAGS[0], true));
    stage.get().flags[0] = true;
    stage.free_player();
    if skipped {
        stage.act(Action::SnapCamera);
    }
}

async fn talk_to_granny(stage: Shared) {
    stage.get().leads_camera = true;
    let granny = stage.granny(|granny| {
        granny.animation.play(&GRANNY_IDLE);
        granny.position
    });
    // The original enters one routine through another, and then a third.
    frame().await;
    frame().await;
    stage.act(Action::StartDummy);
    nested(stage.walk_to_exactly(granny.x as i32 - 20)).await;
    stage.face(Facing::Right);
    stage.granny(|granny| granny.facing = Facing::Left);
    frame().await;
    frame().await;
    frame().await;
    let middle = (stage.body().x + granny.x) / 2.0 - stage.get().camera.x;
    nested(stage.zoom_to(middle, 116.0)).await;
    let text = {
        let stage = stage.get();
        stage.texts.granny[if stage.flags[1] { 2 } else { 1 }].clone()
    };
    nested(stage.say(text, &[])).await;
    nested(stage.zoom_back()).await;
    end_talk(&stage);
}

fn end_talk(stage: &Shared) {
    {
        let stage = &mut *stage.get();
        let talk = if stage.flags[1] { 2 } else { 1 };
        if !std::mem::replace(&mut stage.flags[talk], true) {
            let flag = GRANNY_FLAGS[talk];
            stage.actions.push(Action::SetFlag(flag, true));
        }
        if talk == 2 {
            stage.talker = None;
        }
    }
    stage.free_player();
}

impl Shared {
    /// Ends the scene and hands the player back.
    fn free_player(&self) {
        let stage = &mut *self.get();
        stage.cutscene = None;
        stage.leads_camera = false;
        stage.actions.push(Action::EndDummy);
    }
}

// ---------------------------------------------------------------------------
// The gondola
// ---------------------------------------------------------------------------

async fn ride_gondola(stage: Shared) {
    stage.act(Action::StartDummy);
    let x = stage.gondola_at().x as i32 + 16;
    nested(stage.walk_to_exactly(x)).await;
    while !stage.body().on_ground {
        frame().await;
    }
    stage.act(Action::PlayMusic("event:/music/lvl1/theo"));
    let text = stage.get().texts.gondola.clone();
    nested(stage.say(text, &GONDOLA_CUES)).await;
    nested(show_photo(&stage)).await;
    stage.get().rumbler = None;
    stage.get().cutscene = None;
    stage.get().leaving = true;
    stage.sound("event:/game/general/spotlight_outro", Point::default());
    stage.start_wipe(1.8, true, true, true);
    // It stays black for a moment. The scene is over, so nothing else runs.
    frame().await;
    stage.wipe_done().await;
    frame().await;
    stage.act(Action::LeaveChapter);
}

/// Theo runs off a ledge.
async fn theo_enters(stage: &Shared) {
    stage.face(Facing::Left);
    wait(0.2).await;
    let left = stage.get().bounds.x as f32;
    let from = stage.theo_at();
    nested(stage.pan_to(point(left, from.y - 90.0), 1.0, cube_in_out)).await;
    stage.theo(|theo| theo.visible = true);
    nested(stage.theo_walks_to(shifted(from, 35.0, 0.0))).await;
    wait(0.6).await;
    nested(stage.theo_walks_to(shifted(from, 60.0, 0.0))).await;
    let event = "event:/game/04_cliffside/gondola_theo_fall";
    stage.sound(event, stage.theo_at());
    stage.theo_plays(&THEO_AT_EDGE);
    wait(1.0).await;
    stage.theo_plays(&THEO_FALL);
    stage.theo(|theo| {
        theo.position.x += 4.0;
        theo.in_front = true;
    });
    let mut speed = 80.0;
    while stage.theo_at().y < stage.body().y {
        stage.theo(|theo| theo.position.y = gain(theo.position.y, speed));
        speed = gain(speed, 120.0);
        frame().await;
    }
    stage.shake((0.0, 1.0));
    stage.rumble(1.0, 0.25);
    let ground = stage.body().y;
    stage.theo_plays(&THEO_HIT_GROUND);
    stage.theo(|theo| {
        theo.position.y = ground;
        theo.still = true;
        theo.in_front = false;
        theo.scale = point(1.3, 0.8);
    });
    wait(0.5).await;
    let from = stage.theo(|theo| theo.scale);
    let squashed = stage.clone();
    stage.spawn(tween(2.0, move |progress| {
        let scale = lerp_point(from, point(1.0, 1.0), progress);
        squashed.theo(|theo| theo.scale = scale);
    }));
    let view = point(left, stage.theo_at().y - 120.0);
    nested(stage.pan_to(view, 1.0, cube_in_out)).await;
    wait(0.6).await;
}

async fn theo_gets_up(stage: &Shared) {
    wait(1.4).await;
    let event = "event:/game/04_cliffside/gondola_theo_recover";
    stage.sound(event, stage.theo_at());
    stage.theo(|theo| theo.still = false);
    stage.theo_plays(&THEO_GET_UP);
    wait(1.6).await;
    let target = point(stage.gondola_at().x - 50.0, stage.body().y);
    nested(stage.theo_walks_to(target)).await;
    wait(0.2).await;
}

async fn look_at_lever(stage: &Shared) {
    let target = point(stage.gondola_at().x + 7.0, stage.theo_at().y);
    nested(stage.theo_walks_to(target)).await;
    stage.face(Facing::Right);
    stage.theo(|theo| theo.scale.x = -1.0);
}

async fn pull_lever(stage: &Shared) {
    let walks = stage.clone();
    let x = stage.gondola_at().x as i32 - 7;
    stage.spawn(async move { walks.walk_to_exactly(x).await });
    stage.theo(|theo| theo.scale.x = -1.0);
    wait(0.2).await;
    let event = "event:/game/04_cliffside/gondola_theo_lever_start";
    stage.sound(event, stage.theo_at());
    stage.theo_plays(&THEO_PULL);
    wait(1.0).await;
    stage.rumble(0.4, 0.25);
    stage.gondola(|gondola| {
        if let Some(lever) = &mut gondola.lever {
            lever.pulled = 1.0;
        }
    });
    stage.theo_plays(&THEO_FALL_OVER);
    wait(0.6).await;
    stage.shake((0.0, 0.0));
    stage.rumble(1.0, 0.5);
    wait(0.5).await;
    let view = shifted(stage.gondola_at(), -160.0, -120.0);
    nested(stage.pan_to(view, 1.0, cube_in_out)).await;
    wait(0.5).await;
    {
        let feet = stage.body();
        let stage = &mut *stage.get();
        let (gondola, theo) = (stage.gondola.as_mut(), stage.theo.as_ref());
        let (gondola, theo) = (gondola.expect("it leaves"), theo.expect("he rides"));
        let bottom = stage.camera.y - Sky::CLOUDS.1;
        stage.sky.clouds = Some((bottom - Sky::CLOUDS.0, bottom));
        stage.holds = true;
        stage.theo_x = theo.position.x - gondola.position.x;
        stage.player_x = feet.x - gondola.position.x;
        stage.speed = 32.0;
        stage.ride = Ride::ToCenter;
        gondola.rotation_speed = 1.0;
    }
    stage.act(Action::StartFrozen);
    let music = stage.clone();
    stage.spawn(tween(16.0, move |progress| {
        music.act(Action::SetMusicParameter("fade", 1.0 - progress));
    }));
    let cliff = stage.gondola(|gondola| gondola.left_cliff());
    stage.act(Action::StartSound {
        voice: Voice::Winch,
        event: "event:/game/04_cliffside/gondola_cliffmechanism_start",
        at: cliff,
    });
    stage.start_loop(Voice::Moving, GONDOLA_MOVES);
    stage.shake((0.0, 0.0));
    stage.rumble(1.0, 1.0);
    wait(1.0).await;
    nested(stage.theo_walks_aboard(12.0, false)).await;
    wait(0.2).await;
    stage.theo(|theo| theo.scale.x = -1.0);
}

const GONDOLA_MOVES: &str = "event:/game/04_cliffside/gondola_movement_loop";

async fn reach_center(stage: &Shared) {
    while stage.get().ride != Ride::InCenter {
        frame().await;
    }
    stage.theo(|theo| theo.scale.x = 1.0);
    wait(1.0).await;
    nested(stage.walk_aboard(-20.0)).await;
    wait(0.5).await;
}

/// Theo takes a photo, the gondola stops, and Badeline comes.
async fn take_selfie(stage: &Shared) {
    stage.act(Action::PlayMusic("event:/music/lvl4/minigame"));
    let zooms = stage.clone();
    stage.spawn(async move { zooms.zoom_to(160.0, 110.0).await });
    wait(0.3).await;
    stage.theo(|theo| theo.scale.x = 1.0);
    wait(0.2).await;
    let beside = stage.get().theo_x - 8.0;
    let walks = stage.clone();
    stage.spawn(async move { walks.walk_aboard(beside).await });
    wait(0.4).await;
    let event = "event:/game/04_cliffside/gondola_theoselfie_halt";
    stage.sound(event, stage.theo_at());
    stage.theo_plays(&THEO_HOLD_PHONE);
    wait(1.5).await;
    let heading = stage.gondola(|gondola| {
        gondola.rotation_speed = -1.0;
        gondola.heading()
    });
    {
        let stage = &mut *stage.get();
        stage.theo_x += 4.0;
        stage.player_x += 4.0;
        stage.ride = Ride::Stopped;
    }
    stage.rumble(1.0, 0.5);
    stage.theo_plays(&THEO_TAKE_PHOTO);
    let view = shifted(stage.gondola_at(), -160.0, -120.0);
    let ahead = shifted(view, heading.x * 32.0, heading.y * 32.0);
    let pans = stage.clone();
    stage.spawn(async move { pans.pan_to(ahead, 0.3, cube_out).await });
    wait(0.5).await;
    stage.act(Action::Flash);
    // The original greets her before it places her, so at the map's origin.
    let nowhere = Point::default();
    stage.next_tick(move |stage| stage.badeline = Some(Badeline { position: nowhere }));
    stage.sound("event:/char/badeline/appear", nowhere);
    stage.rumble(0.4, 0.25);
    stage.puff(nowhere);
    stage.act(Action::StopSound(Voice::Moving));
    let event = "event:/game/04_cliffside/gondola_halted_loop";
    stage.start_loop(Voice::Halted, event);
    stage.get().ride = Ride::Shaking;
    nested(stage.pan_to(view, 1.0, cube_in_out)).await;
    wait(1.0).await;
}

impl Shared {
    /// Badeline comes or goes in a puff.
    fn puff(&self, feet: Point) {
        let at = shifted(feet, 0.0, BADELINE_MIDDLE);
        self.act(Action::Burst {
            at,
            seconds: 0.5,
            radius: (24.0, 96.0),
            strength: 0.4,
        });
        self.act(Action::Particles {
            kind: Particle::Vanish,
            count: 12,
            at,
            spread: point(6.0, 6.0),
        });
    }

    /// Hair reaches in from both sides, from `from` to `distance` pixels from
    /// the middle of the view.
    fn reach_in(&self, layer: usize, distance: f32, from: f32) {
        self.next_tick(move |stage| {
            let middle = shifted(stage.camera, 160.0, 90.0);
            for side in [-1.0, 1.0] {
                // The original shakes the nodes by up to 8 pixels each way.
                let mut near = |x: f32| {
                    let (a, b) = (stage.random.next(), stage.random.next());
                    let jitter = |value: f32| (value * 16.0).floor() - 8.0;
                    shifted(middle, side * x + jitter(a), jitter(b))
                };
                let nodes = [near(from), near(800.0)];
                stage.tentacles.push(Tentacles {
                    layer,
                    nodes,
                    reaches: shifted(middle, side * distance, 0.0),
                });
            }
        });
    }
}

async fn player_wanders(stage: &Shared) {
    nested(stage.walk_aboard(-20.0)).await;
    stage.theo(|theo| theo.scale.x = -1.0);
    wait(0.5).await;
    nested(stage.walk_aboard(20.0)).await;
    wait(0.5).await;
    nested(stage.walk_aboard(-10.0)).await;
    wait(0.5).await;
    stage.face(Facing::Right);
}

async fn lever_snaps(stage: &Shared) {
    nested(stage.theo_walks_aboard(7.0, true)).await;
    let event = "event:/game/04_cliffside/gondola_theo_lever_fail";
    stage.sound(event, stage.theo_at());
    stage.theo_plays(&THEO_PULL);
    wait(1.0).await;
    stage.theo_plays(&THEO_FALL_OVER);
    wait(1.0).await;
    stage.gondola(Gondola::break_lever);
    stage.rumble(0.4, 0.25);
    stage.shake((0.0, 0.0));
    wait(2.5).await;
}

async fn darkness_comes(stage: &Shared) {
    stage.act(Action::SetMusicParameter("calm", 0.0));
    wait(0.25).await;
    stage.act(Action::PlayerAnimation(Some("tired")));
    wait(0.25).await;
    let badeline = stage.get().badeline;
    if let Some(Badeline { position }) = badeline {
        stage.sound("event:/char/badeline/disappear", position);
        stage.puff(position);
    }
    stage.next_tick(|stage| stage.badeline = None);
    wait(0.3).await;
    stage.act(Action::FadeColorGrade {
        grade: "panicattack",
        speed: 1.0,
    });
    stage.shake((0.0, 0.0));
    stage.rumble(0.15, 0.25);
    stage.reach_in(3, 90.0, 200.0);
    let event = "event:/game/04_cliffside/gondola_scaryhair_01";
    stage.sound(event, stage.gondola_at());
    over_late(2.0, |progress| {
        let stage = &mut *stage.get();
        stage.sky.darkness = progress;
        stage.unease = progress;
        stage.sky.snow = 1.0 - progress;
    })
    .await;
    wait(0.25).await;
}

async fn darkness_grows(stage: &Shared) {
    stage.shake((0.0, 0.0));
    stage.rumble(0.4, 0.25);
    let event = "event:/game/04_cliffside/gondola_scaryhair_02";
    stage.sound(event, stage.gondola_at());
    stage.reach_in(2, 60.0, 200.0);
    nested(stage.theo_walks_aboard(0.0, true)).await;
    stage.theo_plays(&THEO_COMFORT);
}

async fn breath_stops(stage: &Shared) {
    stage.shake((0.0, 0.0));
    stage.rumble(1.0, 0.25);
    let event = "event:/game/04_cliffside/gondola_scaryhair_03";
    stage.sound(event, stage.gondola_at());
    stage.reach_in(1, 30.0, 200.0);
    stage.reach_in(0, 0.0, 100.0);
    stage.next_tick(|stage| stage.rumbler = Some((0.2, 0.2)));
    frame().await;
}

async fn breathe(stage: &Shared) {
    let routine = Box::pin(play_breathing(stage.clone()));
    stage.next_tick(|stage| {
        stage.breathing = Some(Breathing::new());
        stage.breath_scripts = vec![Some(routine)];
    });
    let is_done = || {
        let stage = stage.get();
        stage.breathing.as_ref().is_some_and(|it| it.completed)
    };
    while !is_done() {
        frame().await;
    }
    stage.next_tick(|stage| stage.tentacles.clear());
    {
        // The snow stays as thin as the darkness left it.
        let stage = &mut *stage.get();
        stage.unease = 0.0;
        stage.sky.darkness = 0.0;
        stage.zoom = Zoom::default();
    }
    stage.act(Action::SetColorGrade(None));
    wait(0.5).await;
    let event = "event:/game/04_cliffside/gondola_restart";
    stage.sound(event, stage.gondola_at());
    wait(1.0).await;
    stage.start_loop(Voice::Moving, GONDOLA_MOVES);
    stage.act(Action::StopSound(Voice::Halted));
    stage.shake((0.0, 0.0));
    stage.rumble(1.0, 0.5);
    stage.get().ride = Ride::InCenter;
    stage.gondola(|gondola| gondola.rotation_speed = 0.5);
    wait(1.2).await;
}

async fn ascend(stage: &Shared) {
    stage.get().ride = Ride::ToEnd;
    while stage.get().ride != Ride::Stopped {
        frame().await;
    }
    stage.shake((0.0, 0.0));
    stage.rumble(1.0, 0.5);
    stage.get().loops = None;
    stage.act(Action::StopSound(Voice::Moving));
    let event = "event:/game/04_cliffside/gondola_finish";
    stage.sound(event, stage.gondola_at());
    stage.gondola(|gondola| gondola.rotation_speed = 0.5);
    wait(0.1).await;
    while stage.gondola(|gondola| gondola.rotation) > 0.0 {
        frame().await;
    }
    stage.gondola(|gondola| {
        gondola.rotation = 0.0;
        gondola.rotation_speed = 0.0;
    });
    stage.shake((0.0, 0.0));
    stage.get().holds = false;
    stage.act(Action::StepOff);
    stage.theo_plays(&THEO_LET_GO);
    stage.theo(|theo| theo.scale.x = 1.0);
    let gondola = stage.gondola_at();
    nested(stage.walk_to(gondola.x + 80.0)).await;
    stage.act(Action::PlayerAnimation(Some("tired")));
    let target = point(gondola.x + 64.0, stage.theo_at().y);
    nested(stage.theo_walks_to(target)).await;
    wait(0.5).await;
}

async fn show_photo(stage: &Shared) {
    stage.theo(|theo| theo.scale.x = -1.0);
    wait(0.25).await;
    nested(stage.walk_to(stage.theo_at().x + 5.0)).await;
    wait(1.0).await;
    let from = point(992.0, 1080.0 + Selfie::SIZE / 2.0);
    nested(async {
        let event = "event:/game/02_old_site/theoselfie_photo_in";
        stage.sound(event, Point::default());
        let mut percent = 0.0;
        while percent < 1.0 {
            percent += DELTA;
            stage.get().selfie = Some(Selfie {
                position: lerp_point(from, SCREEN_CENTER, cube_out(percent)),
                rotation: lerp(0.5, 0.0, back_out(percent)),
                ..Selfie::default()
            });
            frame().await;
        }
    })
    .await;
    nested(async {
        let waits = |waits| {
            if let Some(selfie) = &mut stage.get().selfie {
                selfie.waits = waits;
            }
        };
        waits(true);
        let is_pressed = || {
            let input = stage.get().input;
            input.confirm || input.cancel
        };
        while !is_pressed() {
            frame().await;
        }
        stage.sound("event:/ui/main/button_lowkey", Point::default());
        waits(false);
    })
    .await;
}

// ---------------------------------------------------------------------------
// Skipping, and the textbox
// ---------------------------------------------------------------------------

/// Runs alone: nothing else moves until it ends.
async fn skip(stage: Shared, scene: Cutscene) {
    stage.start_wipe(0.25, true, false, true);
    nested(stage.wipe_done()).await;
    match scene {
        Cutscene::Granny => end_meeting(&stage, true),
        Cutscene::GrannyTalk => end_talk(&stage),
        Cutscene::Gondola => {
            stage.get().leaving = true;
            return stage.act(Action::LeaveChapter);
        }
    }
    stage.get().zoom = Zoom::default();
    stage.start_wipe(0.25, false, false, false);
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
        Cue::Laugh => {
            stage.granny(|granny| granny.animation.play(&GRANNY_LAUGH));
            wait(1.0).await;
        }
        Cue::StopLaughing => {
            stage.granny(|granny| granny.animation.play(&GRANNY_IDLE));
            wait(0.25).await;
        }
        Cue::Beat => wait(1.2).await,
        Cue::ZoomIn => nested(stage.zoom_to(123.0, 116.0)).await,
        Cue::TurnAround => {
            wait(0.2).await;
            stage.face(Facing::Left);
            wait(0.1).await;
        }
        Cue::Approach => {
            let x = stage.granny(|granny| granny.position.x) - 20.0;
            nested(stage.walk_to(x)).await;
        }
        Cue::WalkPast => {
            let x = stage.granny(|granny| granny.position.x) as i32 + 30;
            nested(stage.walk_to_exactly(x)).await;
        }
        Cue::TheoEnters => theo_enters(stage).await,
        Cue::CheckOnTheo => {
            let x = stage.gondola_at().x - 18.0;
            nested(stage.walk_to(x)).await;
        }
        Cue::TheoGetsUp => theo_gets_up(stage).await,
        Cue::LookAtLever => look_at_lever(stage).await,
        Cue::PullLever => pull_lever(stage).await,
        Cue::Pause => wait(1.0).await,
        Cue::ReachCenter => reach_center(stage).await,
        Cue::TakeSelfie => take_selfie(stage).await,
        Cue::PlayerWanders => player_wanders(stage).await,
        Cue::LeverSnaps => lever_snaps(stage).await,
        Cue::DarknessComes => darkness_comes(stage).await,
        Cue::DarknessGrows => darkness_grows(stage).await,
        Cue::BreathStops => breath_stops(stage).await,
        Cue::Breathe => breathe(stage).await,
        Cue::Ascend => ascend(stage).await,
        Cue::TheoTakesPhone => {
            stage.face(Facing::Right);
            wait(0.25).await;
            stage.theo_plays(&THEO_USE_PHONE);
            wait(2.0).await;
        }
        Cue::FaceTheo => {
            stage.act(Action::PlayerAnimation(None));
            wait(0.2).await;
            stage.face(Facing::Left);
            wait(0.2).await;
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
// The story of a room
// ---------------------------------------------------------------------------

pub struct GoldenRidge {
    stage: Shared,
    /// The `{trigger}` that the textbox waits for.
    cue: Option<Script>,
    skip: Option<Script>,
}

impl GoldenRidge {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        let stage = &mut *self.stage.get();
        tour.all("ridge granny", stage.granny.iter_mut().map(|it| &mut it.position));
        tour.all("ridge theo", stage.theo.iter_mut().map(|it| &mut it.position));
        tour.all("ridge badeline", stage.badeline.iter_mut().map(|it| &mut it.position));
        tour.all("gondola", stage.gondola.iter_mut().map(|it| &mut it.position));
        tour.all("ridge gate", stage.gates.iter_mut().map(|it| &mut it.position));
    }

    /// A copy with a stage of its own. Scripts do not come along: see
    /// [`crate::runtime::copy_whole`].
    pub(crate) fn copy(&self) -> GoldenRidge {
        GoldenRidge {
            stage: self.stage.copy(),
            cue: self.cue.clone(),
            skip: self.skip.clone(),
        }
    }

    /// Sets up a room, and adds its gates and the gondola to `world`. `player`
    /// is the hitbox of the player as the room loads, whether they walk in or
    /// come back from a death, because a gate waits for one who stands in it.
    pub fn load(
        room: &Room,
        session: &Session,
        texts: Rc<Texts>,
        player: Option<Rect>,
        world: &mut World,
    ) -> GoldenRidge {
        let flags = GRANNY_FLAGS.map(|flag| session.flag(flag));
        let mut stage = Stage {
            texts,
            bounds: room.bounds,
            flags,
            input: Input::default(),
            camera: Point::default(),
            body: None,
            leads_camera: false,
            granny: None,
            talker: None,
            granny_waits: !flags[0],
            theo: None,
            theo_waits: false,
            badeline: None,
            gondola: None,
            ride: Ride::Stopped,
            percent: 0.0,
            speed: 0.0,
            holds: false,
            theo_x: 0.0,
            player_x: 0.0,
            shake_timer: 0.0,
            loops: None,
            sky: Sky {
                offset: Point::default(),
                clouds: None,
                clouds_loop: false,
                snow: 1.0,
                darkness: 0.0,
            },
            tentacles: Vec::new(),
            rumbler: None,
            unease: 0.0,
            flicker: 0.0,
            anxiety: 0.0,
            breathing: None,
            selfie: None,
            gates: Vec::new(),
            solids_to_wake: Vec::new(),
            cutscene: None,
            starts: None,
            textbox: None,
            opens_textbox: false,
            cues: &[],
            zoom: Zoom::default(),
            wipe: None,
            leaving: false,
            random: Random(0x9e37_79b9),
            actions: Vec::new(),
            changes: Vec::new(),
            early: Vec::new(),
            late: Vec::new(),
            movers: Vec::new(),
            breath_scripts: Vec::new(),
        };
        let mut shutting = Vec::new();
        for entity in &room.entities {
            let at = in_world(entity.position, room);
            match entity.name.as_str() {
                "npc" => match entity.attributes.text("npc").as_deref() {
                    Some("granny_04_cliffside") => {
                        let mut granny = Granny::new(at);
                        if flags[0] && !flags[1] {
                            granny.animation.play(&GRANNY_LAUGH);
                        }
                        stage.granny = Some(granny);
                        stage.talker = (!flags[2]).then(|| Talker {
                            enabled: flags[0],
                            ..Talker::default()
                        });
                    }
                    Some("theo_04_cliffside") => {
                        stage.theo = Some(Theo::new(at));
                        stage.theo_waits = true;
                    }
                    _ => {}
                },
                "gondola" => stage.gondola = Gondola::load(entity, room, world),
                "ridgeGate" => {
                    if let Some((gate, shuts)) = Gate::load(entity, room, session, player, world) {
                        if shuts {
                            shutting.push(stage.gates.len());
                        }
                        stage.gates.push(gate);
                    }
                }
                _ => {}
            }
        }
        let stage = Shared(Rc::new(RefCell::new(stage)));
        for index in shutting {
            let script = Box::pin(shut_gate(stage.clone(), index));
            stage.get().movers.push(Some(script));
        }
        GoldenRidge {
            stage,
            cue: None,
            skip: None,
        }
    }

    /// Scene.BeforeUpdate adds queued entities before Level.UpdateTime.
    /// The gondola registers completion here. Its script runs after movement.
    #[must_use]
    pub fn begin_tick(&self) -> Vec<Action> {
        let stage = &mut *self.stage.get();
        for change in std::mem::take(&mut stage.changes).into_iter().filter_map(|it| it.0) {
            change(stage);
        }
        std::mem::take(&mut stage.actions)
    }

    /// The first half of a tick: Granny, Theo and the breathing.
    #[must_use]
    pub fn before_player(&mut self, input: Input, player: &Player, world: &World) -> Vec<Action> {
        if self.skip.is_some() {
            return Vec::new();
        }
        if player.state() == State::Dead {
            self.abandon();
        }
        let talks = {
            let stage = &mut *self.stage.get();
            stage.input = input;
            stage.camera = input.camera;
            stage.look(player, world);
            stage.update_theo();
            stage.update_granny()
        };
        self.stage.run(|stage| &mut stage.early, 0..usize::MAX);
        if talks {
            let talk = Box::pin(talk_to_granny(self.stage.clone()));
            let stage = &mut *self.stage.get();
            stage.cutscene = Some(Cutscene::GrannyTalk);
            stage.early.push(Some(talk));
        }
        self.stage.step_breathing();
        std::mem::take(&mut self.stage.get().actions)
    }

    /// The second half of a tick: the scenes, with the player if they are in
    /// one, and what they say. `input` is as in the first half, but for the
    /// camera, which may have moved. `portraits` hears from the textbox only
    /// while one is on screen.
    #[must_use]
    pub fn update(
        &mut self,
        input: Input,
        player: &Player,
        world: &mut World,
        portraits: &mut dyn Portraits,
    ) -> Vec<Action> {
        if let Some(skip) = &mut self.skip {
            if resume(skip) {
                self.skip = None;
            }
            return self.stage.get().finish(world);
        }
        let starts = {
            let stage = &mut *self.stage.get();
            stage.input = input;
            stage.camera = input.camera;
            stage.look(player, world);
            stage.starts.take()
        };
        match starts {
            Some(Cutscene::Granny) => self.stage.spawn(meet_granny(self.stage.clone())),
            Some(Cutscene::Gondola) => self.stage.spawn(ride_gondola(self.stage.clone())),
            _ => {}
        }
        self.stage.run(|stage| &mut stage.late, 0..usize::MAX);
        {
            let stage = &mut *self.stage.get();
            if stage.cutscene == Some(Cutscene::Gondola) {
                stage.update_ride();
            }
            stage.update_rest();
        }
        self.update_textbox(portraits);
        self.stage.run(|stage| &mut stage.movers, 0..usize::MAX);
        let stage = &mut *self.stage.get();
        if let Some(granny) = &mut stage.granny {
            granny.laughter.update();
        }
        if let Some(gondola) = &mut stage.gondola {
            gondola.update();
        }
        for list in [&mut stage.early, &mut stage.late, &mut stage.movers] {
            list.retain(Option::is_some);
        }
        stage.finish(world)
    }

    fn update_textbox(&mut self, portraits: &mut dyn Portraits) {
        // The cues change the stage, so the box leaves it meanwhile.
        let (mut textbox, cues) = {
            let mut stage = self.stage.get();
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

    /// The level will load the room again. Until then no scene goes on.
    fn abandon(&mut self) {
        self.stop_scripts();
        let mut stage = self.stage.get();
        stage.cutscene = None;
        stage.leads_camera = false;
    }

    fn stop_scripts(&mut self) {
        self.cue = None;
        let mut stage = self.stage.get();
        stage.early.clear();
        stage.late.clear();
        stage.breath_scripts.clear();
        stage.changes.clear();
        stage.starts = None;
        stage.textbox = None;
        stage.opens_textbox = false;
    }

    /// Starts to skip the running scene, as the pause menu offers. Returns
    /// false if there is none. Skipping the gondola's ends the chapter.
    pub fn skip_cutscene(&mut self) -> bool {
        let scene = self.stage.get().cutscene;
        let Some(scene) = scene.filter(|_| self.skip.is_none()) else {
            return false;
        };
        self.stop_scripts();
        let mut stage = self.stage.get();
        stage.anxiety = 0.0;
        if scene == Cutscene::Gondola {
            stage.actions.push(Action::StopGameplaySounds);
        }
        // The original hides all of these but the black behind the feather.
        stage.selfie = None;
        if let Some(breathing) = &mut stage.breathing {
            *breathing = Breathing {
                darkness: breathing.darkness,
                ..Breathing::new()
            };
        }
        self.skip = Some(Box::pin(skip(self.stage.clone(), scene)));
        true
    }

    /// Ascend runs after the final snap to the rotating floor. Both riders
    /// step off at the first whole pixel clear of the platform.
    pub(crate) fn step_off(&mut self, player: &mut Player, world: &World) {
        let at = player.place();
        let x = at.x.floor() as i32;
        let mut y = at.y.floor() as i32;
        player.set_position((x, y));
        while world.solid_at(rect(player.hitbox())).is_some() {
            y -= 1;
            player.set_position((x, y));
        }
        self.stage.theo(|theo| theo.position.y = y as f32);
    }

    // What the level asks each tick

    /// The camera goes on following the player, though a scene has them.
    pub fn leads_camera(&self) -> bool {
        self.stage.get().leads_camera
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

    /// Whether the player stands where they can talk to Granny. A press of
    /// Talk must not also dash.
    pub fn can_talk(&self) -> bool {
        let stage = self.stage.get();
        stage.talker.as_ref().is_some_and(|talker| talker.hovered)
    }

    // For drawing. Each borrows the stage, so let go before the next update.

    pub fn prompt(&self) -> Option<Prompt> {
        let stage = self.stage.get();
        let talker = stage.talker.as_ref().filter(|talker| talker.enabled)?;
        Some(Prompt {
            at: shifted(stage.granny.as_ref()?.position, 0.0, -24.0),
            is_lit: talker.lit,
        })
    }

    pub fn zoom(&self) -> Zoom {
        self.stage.get().zoom
    }

    /// How much the screen warps, from its middle.
    pub fn anxiety(&self) -> f32 {
        self.stage.get().anxiety
    }

    pub fn sky(&self) -> Sky {
        self.stage.get().sky
    }

    /// Opacity of the black over everything.
    pub fn darkness(&self) -> f32 {
        self.stage.get().wipe.map_or(0.0, Wipe::opacity)
    }

    /// All but this circle is black.
    pub fn spotlight(&self) -> Option<Spotlight> {
        self.stage.get().wipe.and_then(Wipe::spotlight)
    }

    pub fn draw_with<T>(&self, draw: impl FnOnce(Cast<'_>) -> T) -> T {
        let stage = self.stage.get();
        draw(Cast {
            tentacles: &stage.tentacles,
            gates: &stage.gates,
            granny: stage.granny.as_ref(),
            theo: stage.theo.as_ref().filter(|theo| theo.visible),
            gondola: stage.gondola.as_ref(),
            badeline: stage.badeline,
            breathing: stage.breathing.as_ref(),
            selfie: stage.selfie,
            textbox: stage.textbox.as_ref(),
        })
    }
}

/// What [`GoldenRidge::draw_with`] shows. Granny and Theo are behind the
/// player, and the gates with the other solids. Each part says where else it
/// belongs.
#[derive(Clone, Copy)]
pub struct Cast<'a> {
    pub tentacles: &'a [Tentacles],
    pub gates: &'a [Gate],
    pub granny: Option<&'a Granny>,
    pub theo: Option<&'a Theo>,
    pub gondola: Option<&'a Gondola>,
    pub badeline: Option<Badeline>,
    pub breathing: Option<&'a Breathing>,
    pub selfie: Option<Selfie>,
    pub textbox: Option<&'a Textbox>,
}
