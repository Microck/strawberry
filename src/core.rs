//! The Core: switches that heat and cool it, fireballs that turn to ice, the
//! door that asks for crystal hearts, Granny on both sides of the way in, the
//! words in the void at the end, and the text before the chapter.
//!
//! Its other parts live in modules that serve more than this chapter:
//!
//! - lava, ice blocks and fire barriers in [`crate::hazards`],
//! - the blocks that bounce and crumble in [`crate::traversal`],
//! - the hearts, and the completion they bring, in [`crate::collectibles`].
//!
//! They all follow the temperature that this module decides. Whenever it gives
//! [`Action::ChangeMode`], pass it on at once.
//!
//! [`Core`] is one room. Make one with [`Core::load`] whenever a room loads,
//! after its `World` is made. Then, on each tick that the level itself moves:
//!
//! 1. [`Core::before_player`]
//! 2. `Player::update`, including during Granny's walks
//! 3. [`Core::touch`], beside the other things the player can touch
//! 4. [`Core::update`]
//!
//! Each returns [`Action`]s to do before the next step. While
//! [`Core::skipping`], call `update` alone and move nothing else in the level.
//! While a transition runs, call [`Core::update_transition`] alone. To leave a
//! room for another, first store [`Core::climate`]'s mode in the session, which
//! makes a change last that only this room had. A respawn does not.
//!
//! The arithmetic is that of the original, which works in 64 bits and rounds
//! what it stores to 32. Timers count down in 32 bits, so their lengths in
//! ticks come out the same.
//!
//! As in the Prologue, `async` functions that [`resume`] steps once a tick
//! stand in for the original's coroutines, so that each takes as many frames.

use std::cell::{RefCell, RefMut};
use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use crate::motion::Tour;
use crate::dialog::{
    self, Color, Host, Language, Layout, Metrics, Node, Portrait, SaveField, Text, Textbox,
};
use crate::entities::Effect;
use crate::maps::{self, Entity, Point, Room};
use crate::player::{self, Facing, Player, State, Vec2, vec2};
use crate::prologue::{Portraits, VignetteAction, VignetteChoice, Zoom};
use crate::runtime::{Routine, DELTA, calc};
use crate::save::{CoreMode, SaveData, Session};
use crate::solids::{Axis, PlatformId, Rect, World};
use crate::triggers::Prompt;

/// The map entities that this module stands for. Of the `npc`s it takes those
/// whose name starts with `granny_09_`.
pub const HANDLED: [&str; 5] = [
    "coreModeToggle",
    "fireBall",
    "heartGemDoor",
    "coreMessage",
    "npc",
];

const OUTSIDE_FLAG: &str = "granny_outside";
/// Counts Granny's talks inside.
const TALKS_COUNTER: &str = "granny";
/// Set when the door finds too few hearts. Granny then has a word on it, once.
const LOCKED_FLAG: &str = "granny_door";
const LOCKED_DONE_FLAG: &str = "granny_door_done";

pub(crate) const WALK_SPEED: f32 = 64.0;
/// Seconds that the level stops for as the hidden door hits something.
const LANDING_FREEZE: f32 = 0.1;

/// Granny's lines: outside, then her four talks inside, then the locked door.
const LINES: [&str; 6] = [
    "APP_OLDLADY_A",
    "APP_OLDLADY_B",
    "APP_OLDLADY_C",
    "APP_OLDLADY_D",
    "APP_OLDLADY_E",
    "APP_OLDLADY_LOCKED",
];
const LINE_LOCKED: usize = 5;
const MAX_TALKS: i32 = 4;

// ---------------------------------------------------------------------------
// What goes in and out
// ---------------------------------------------------------------------------

/// The chapter's words in the player's language, laid out once.
pub struct Texts {
    intro: Text,
    lines: Vec<Text>,
    ending: Vec<String>,
}

impl Texts {
    /// `metrics` and `line_height` are those of the language's font.
    pub fn new(
        language: &Language,
        metrics: &dyn Metrics,
        line_height: i32,
        save: Option<SaveField<'_>>,
    ) -> dialog::Result<Texts> {
        let parse = |key: &str, max_line_width, lines| {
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
        let (lines, width) = Textbox::page_size(line_height);
        Ok(Texts {
            intro: parse("APP_INTRO", 960, 8)?,
            lines: LINES
                .iter()
                .map(|key| parse(key, width, lines))
                .collect::<dialog::Result<_>>()?,
            ending: language
                .clean("APP_ENDING")
                .lines()
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect(),
        })
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Input {
    /// Confirm or cancel went down this tick. It turns the textbox's pages.
    pub confirm: bool,
    /// Talk is pressed, counting the 0.08 seconds that the original keeps a
    /// held press.
    pub talk: bool,
    /// Left edge of the view.
    pub camera_x: f32,
    /// Seconds that the level has run, across rooms, counting this tick.
    pub clock: f32,
    /// The assist option, with which fire does not kill.
    pub invincible: bool,
}

/// How the player comes into the room. It decides who moves first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrival {
    /// The level starts with them there.
    Starts,
    /// They come back from a death, with the burst that ends in
    /// [`State::Respawn`]. A level that starts with that burst counts too.
    Respawns,
    /// They walk in from another room.
    WalksIn,
}

/// What a room hands on to the next, and to itself after a death.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Climate {
    /// The temperature now. The session's may lag behind.
    pub mode: CoreMode,
    /// Opacity of the ice on top of the ground.
    pub frost: f32,
}

impl Default for Climate {
    /// Before the first room.
    fn default() -> Climate {
        Climate {
            mode: CoreMode::None,
            frost: 0.0,
        }
    }
}

/// The original's particle types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Particle {
    /// `FireBall.P_FireTrail`, behind the player.
    FireTrail,
    /// `FireBall.P_IceTrail`, behind the player.
    IceTrail,
    /// `FireBall.P_IceBreak`
    IceBreak,
    /// `HeartGemDoor.P_Shimmer`, behind the player.
    Shimmer,
}

/// Something for the level to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Sounds, screen shake, freezes, flags, moved solids and deaths, as for
    /// entities.
    Effect(Effect),
    /// The temperature is now this. Set the session's flag `cold` to match, and
    /// pass it to `Hazards::set_core_mode`, `Music::set_core_mode`,
    /// `Traversal::cold` and the player's `World::cold`. With `lasts`, store it
    /// as the session's `core_mode` too.
    ChangeMode {
        mode: CoreMode,
        lasts: bool,
    },
    SetCounter(&'static str, i32),
    /// `Player::dashes`
    SetDashes(i32),
    StartDummy,
    EndDummy,
    FacePlayer(Facing),
    WalkPlayer(Facing),
    EndWalk { facing: Facing, snap: Option<i32> },
    /// A white flash of this opacity, which fades in a third of a second.
    Flash {
        opacity: f32,
        /// Draw the player over it.
        spares_player: bool,
    },
    /// Shake the controller, for the original's `Medium` or `Long`.
    Rumble {
        strong: bool,
        long: bool,
    },
    /// Loop `event:/env/local/09_core/fireballs_idle`. `track` tells the sounds
    /// of one room apart. Stop them all when the room goes.
    StartFireSound {
        track: usize,
        at: Point,
    },
    MoveFireSound {
        track: usize,
        at: Point,
    },
    StopFireSound(usize),
    /// Granny takes a step. It sounds as the player's would on the ground there.
    Footstep(Point),
    /// Emit `count` particles within `spread` of `at`, on both sides. Without
    /// an `angle` they take their type's own.
    Particles {
        kind: Particle,
        count: u32,
        at: Point,
        spread: Point,
        angle: Option<f32>,
    },
    /// Take away the dash block that is at `area`, if it is still there. As when
    /// a dash breaks one, it stops being solid now, and leaves with its pause on
    /// the next tick. When the door strikes, debris flies silently from its foot.
    RemoveDashBlock {
        area: Rect,
        strike: Option<Vec2>,
    },
    /// Call `Player::point_bounce` from 8 pixels to the right of their feet.
    ThrowPlayer,
    /// The line across the screen breaks up: emit a `HeartGemDoor.P_Slice` on
    /// each column of pixels in view at height `y`, but not from `from` up to
    /// `to`, where the door is.
    ShatterLine {
        y: f32,
        from: f32,
        to: f32,
    },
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

// ---------------------------------------------------------------------------
// Arithmetic
// ---------------------------------------------------------------------------

/// Widens, for a sum or product that the original rounds only once.
fn wide(value: f32) -> f64 {
    f64::from(value)
}

/// [`DELTA`] times some factors, rounded once.
fn per_tick(factors: &[f32]) -> f32 {
    factors
        .iter()
        .fold(wide(DELTA), |product, factor| product * wide(*factor)) as f32
}

fn approach(value: f32, target: f32, step: f32) -> f32 {
    if value > target {
        (value - step).max(target)
    } else {
        (value + step).min(target)
    }
}

fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    (wide(from) + (wide(to) - wide(from)) * wide(amount)) as f32
}

/// How far `value` is on the way between the two, from 0 to 1.
fn part(value: f32, from: f32, to: f32) -> f32 {
    (((wide(value) - wide(from)) / (wide(to) - wide(from))) as f32).clamp(0.0, 1.0)
}

fn cube_in(t: f32) -> f32 {
    (wide(t) * wide(t) * wide(t)) as f32
}

fn cube_out(t: f32) -> f32 {
    1.0 - cube_in(1.0 - t)
}

fn cube_in_out(t: f32) -> f32 {
    if t <= 0.5 {
        cube_in(t * 2.0) / 2.0
    } else {
        let end = cube_out((wide(t) * 2.0 - 1.0) as f32);
        (wide(end) / 2.0 + 0.5) as f32
    }
}

fn sine_in_out(t: f32) -> f32 {
    let cosine = (wide(PI) * wide(t.clamp(0.0, 1.0))).cos() as f32;
    (-wide(cosine) / 2.0 + 0.5) as f32
}

/// The game's `Math.Sign`, which unlike `signum` has a zero.
fn sign(value: f32) -> i32 {
    i32::from(value > 0.0) - i32::from(value < 0.0)
}

const fn point(x: f32, y: f32) -> Point {
    Point { x, y }
}

fn squared_distance(from: Point, to: Point) -> f32 {
    let (x, y) = (wide(from.x) - wide(to.x), wide(from.y) - wide(to.y));
    (x * x + y * y) as f32
}

fn distance(from: Point, to: Point) -> f32 {
    let (x, y) = (wide(from.x - to.x), wide(from.y - to.y));
    (x * x + y * y).sqrt() as f32
}

/// Scales a vector to length 1. One of no length stays.
fn unit(vector: Vec2) -> Vec2 {
    if vector == Vec2::ZERO {
        return vector;
    }
    let (x, y) = (wide(vector.x), wide(vector.y));
    let shrink = (1.0 / wide((x * x + y * y).sqrt() as f32)) as f32;
    vec2(vector.x * shrink, vector.y * shrink)
}

/// The point of the line from `from` to `to` that is closest to `at`.
fn closest_on_line(from: Point, to: Point, at: Point) -> Point {
    let dot = |a: Point, b: Point| wide(a.x) * wide(b.x) + wide(a.y) * wide(b.y);
    let way = point(to.x - from.x, to.y - from.y);
    let gone = point(at.x - from.x, at.y - from.y);
    let amount = (wide(dot(gone, way) as f32) / wide(dot(way, way) as f32)) as f32;
    let amount = amount.clamp(0.0, 1.0);
    point(from.x + way.x * amount, from.y + way.y * amount)
}

/// Looks left to chance, which the original draws from a generator seeded by
/// the clock. A fixed seed keeps replays exact. This is xorshift.
#[derive(Clone)]
struct Random(u32);

impl Random {
    fn range(&mut self, from: f32, to: f32) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        from + (to - from) * (self.0 >> 8) as f32 / (1 << 24) as f32
    }
}

fn in_world(point: Point, room: &Room) -> Point {
    Point {
        x: room.bounds.x as f32 + point.x,
        y: room.bounds.y as f32 + point.y,
    }
}

fn sound(event: &'static str, position: Point) -> Action {
    Action::Effect(Effect::Sound {
        event,
        position,
        parameters: Vec::new(),
    })
}

fn shake(seconds: f32) -> Action {
    Action::Effect(Effect::Shake {
        direction: (0.0, 0.0),
        seconds,
    })
}

fn set_flag(flag: impl Into<String>) -> Action {
    Action::Effect(Effect::SetFlag(flag.into()))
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
    TO_HOT: "objects/coreFlipSwitch/switch", 0.08, [10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0], HOT;
    HOT: "objects/coreFlipSwitch/switch", 0.08, [0, 1], HOT;
    TO_HOT_OFF: "objects/coreFlipSwitch/switch", 0.08,
        [10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0, 15, 16];
    HOT_OFF: "objects/coreFlipSwitch/switch", 0.08, [16], HOT_OFF;
    TO_COLD: "objects/coreFlipSwitch/switch", 0.08, [2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12], COLD;
    COLD: "objects/coreFlipSwitch/switch", 0.08, [11, 12], COLD;
    TO_COLD_OFF: "objects/coreFlipSwitch/switch", 0.08,
        [2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14];
    COLD_OFF: "objects/coreFlipSwitch/switch", 0.08, [14], COLD_OFF;

    FIRE: "objects/fireball/fireball", 0.08, [0, 1, 2, 3, 4, 5, 6, 7], FIRE;
    ICE: "objects/fireball/fireball", 0.08,
        [8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17], ICE;
    SHATTER: "objects/fireball/fireball", 0.08, [19, 20, 21, 22, 23, 24];

    GRANNY_IDLE: "characters/oldlady/idle", 0.15,
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11], GRANNY_IDLE;
    GRANNY_WALK: "characters/oldlady/walk", 0.1, [0, 1, 2, 3, 4, 5, 6, 7], GRANNY_WALK;
    GRANNY_LAUGH: "characters/oldlady/laugh", 0.1, [0, 1, 2, 3], GRANNY_LAUGH;
}

/// An image of the gameplay atlas: its prefix and frame, for `Atlas::frame`.
pub type Image = (&'static str, usize);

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

    fn starting_anywhere(clip: &'static Clip, random: &mut Random) -> Animation {
        Animation {
            clip,
            frame: random.range(0.0, clip.frames.len() as f32) as usize,
            timer: random.range(0.0, clip.delay),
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
            }
        }
        true
    }

    fn image(&self) -> Image {
        (self.clip.path, self.clip.frames[self.frame])
    }
}

// ---------------------------------------------------------------------------
// The player
// ---------------------------------------------------------------------------

/// The player as seen at the start of this part of the tick.
#[derive(Clone, Copy)]
struct Body {
    x: f32,
    hitbox: Rect,
    center: Point,
    facing: Facing,
    on_ground: bool,
    /// Free to walk, jump and talk.
    in_control: bool,
}

// ---------------------------------------------------------------------------
// Switches
// ---------------------------------------------------------------------------

/// Turns the core hot or cold.
#[derive(Clone)]
pub struct Switch {
    /// Its middle, which the image is centred on.
    pub position: Point,
    only_heats: bool,
    only_cools: bool,
    /// Whether the change outlasts a death.
    lasts: bool,
    cold: bool,
    /// Until it works again.
    cooldown: f32,
    animation: Animation,
}

impl Switch {
    fn load(entity: &Entity, at: Point, cold: bool) -> Switch {
        let is = |key| entity.attributes.bool(key).unwrap_or(false);
        let mut switch = Switch {
            position: at,
            only_heats: is("onlyFire"),
            only_cools: is("onlyIce"),
            lasts: is("persistent"),
            cold,
            cooldown: 0.0,
            animation: Animation::new(&HOT),
        };
        switch.animation = Animation::new(match (cold, switch.works()) {
            (true, true) => &COLD,
            (true, false) => &COLD_OFF,
            (false, true) => &HOT,
            (false, false) => &HOT_OFF,
        });
        switch
    }

    /// Whether it does anything at this temperature.
    fn works(&self) -> bool {
        (!self.only_heats || self.cold) && (!self.only_cools || !self.cold)
    }

    fn area(&self) -> Rect {
        Rect::new(
            self.position.x as i32 - 8,
            self.position.y as i32 - 12,
            16,
            24,
        )
    }

    fn follow(&mut self, cold: bool) {
        self.cold = cold;
        self.animation.play(match (cold, self.works()) {
            (true, true) => &TO_COLD,
            (true, false) => &TO_COLD_OFF,
            (false, true) => &TO_HOT,
            (false, false) => &TO_HOT_OFF,
        });
    }

    pub fn image(&self) -> Image {
        self.animation.image()
    }
}

// ---------------------------------------------------------------------------
// Fireballs
// ---------------------------------------------------------------------------

/// The way that some fireballs share.
#[derive(Clone)]
struct Track {
    nodes: Vec<Point>,
    /// How far each node is from the first, along the way.
    lengths: Vec<f32>,
    /// Laps a second at full speed.
    speed: f32,
    plays_sound: bool,
}

impl Track {
    fn load(entity: &Entity, at: Point, room: &Room) -> Track {
        let nodes: Vec<_> = std::iter::once(at)
            .chain(entity.nodes.iter().map(|node| in_world(*node, room)))
            .collect();
        let mut lengths = vec![0.0];
        for pair in nodes.windows(2) {
            let so_far = lengths[lengths.len() - 1];
            lengths.push(so_far + distance(pair[0], pair[1]));
        }
        let factor = entity.attributes.float("speed").unwrap_or(1.0);
        let total = lengths[lengths.len() - 1];
        Track {
            speed: (60.0 / wide(total) * wide(factor)) as f32,
            nodes,
            lengths,
            plays_sound: false,
        }
    }

    fn is_closed(&self) -> bool {
        self.nodes.first() == self.nodes.last()
    }

    fn at(&self, percent: f32) -> Point {
        let last = self.nodes.len() - 1;
        if percent <= 0.0 {
            return self.nodes[0];
        }
        if percent >= 1.0 {
            return self.nodes[last];
        }
        let total = self.lengths[last];
        let gone = total * percent;
        let ends = 1..last;
        let end = ends.into_iter().find(|end| self.lengths[*end] > gone);
        let end = end.unwrap_or(last);
        let share = |node: usize| self.lengths[node] / total;
        let amount = part(percent, share(end - 1), share(end));
        let (from, to) = (self.nodes[end - 1], self.nodes[end]);
        point(lerp(from.x, to.x, amount), lerp(from.y, to.y, amount))
    }

    /// Where its sound comes from: as close to the player as the way goes.
    fn sound_at(&self, player: Point) -> Point {
        let mut closest = self.nodes[0];
        let mut best = f32::INFINITY;
        for pair in self.nodes.windows(2) {
            let at = closest_on_line(pair[0], pair[1], player);
            let far = distance(at, player);
            if far < best {
                (closest, best) = (at, far);
            }
        }
        closest
    }
}

/// Fire that kills, or ice that breaks when the player jumps on it.
#[derive(Clone)]
pub struct FireBall {
    pub position: Point,
    /// Index of its [`Track`].
    track: usize,
    /// The first of its track, which moves before the rest and carries the
    /// sound.
    leads: bool,
    /// How far along its way it is, from 0 to 1.
    percent: f32,
    /// It speeds up and slows down with the temperature.
    pace: f32,
    pub ice: bool,
    /// Gone until it comes round again.
    pub broken: bool,
    animation: Animation,
    recoil: Recoil,
}

impl FireBall {
    const RADIUS: f32 = 6.0;
    /// Feet at most this far below the middle land on it.
    const TOP: f32 = 4.0;

    /// The image, to centre on [`FireBall::image_at`]. Give it a black outline
    /// unless it is broken.
    pub fn image(&self) -> Image {
        self.animation.image()
    }

    pub fn image_at(&self) -> Point {
        let sway = wide(self.recoil.value) * 8.0;
        let Vec2 { x, y } = self.recoil.direction;
        point(
            (wide(self.position.x) + wide(x) * sway) as f32,
            (wide(self.position.y) + wide(y) * sway) as f32,
        )
    }

    fn look(&mut self, random: &mut Random) {
        let clip = if self.ice { &ICE } else { &FIRE };
        if !self.animation.plays(clip) {
            self.animation = Animation::starting_anywhere(clip, random);
        }
    }

    fn update(&mut self, track: &Track, random: &mut Random) {
        self.animation.update();
        self.recoil.update();
        let pace = if self.ice { 0.5 } else { 1.0 };
        self.pace = approach(self.pace, pace, 2.0 * DELTA);
        let step = wide(track.speed) * wide(self.pace) * wide(DELTA);
        self.percent = (wide(self.percent) + step) as f32;
        if self.percent >= 1.0 {
            self.percent %= 1.0;
            // On a closed way it would come back in the player's face.
            if self.broken && !track.is_closed() {
                self.broken = false;
                self.look(random);
            }
        }
        self.position = track.at(self.percent);
    }

    /// Whether the ball itself overlaps a box. A touch at the edge is none.
    fn overlaps(&self, area: Rect) -> bool {
        let (left, top) = (area.x as f32, area.y as f32);
        let (right, bottom) = (area.right() as f32, area.bottom() as f32);
        let nearest = point(
            self.position.x.clamp(left, right),
            self.position.y.clamp(top, bottom),
        );
        squared_distance(self.position, nearest) < Self::RADIUS * Self::RADIUS
    }

    /// Whether a box overlaps the wider area that feet land on.
    fn is_under(&self, area: Rect) -> bool {
        let (left, top) = (self.position.x - 8.0, self.position.y - 3.0);
        area.right() as f32 > left
            && (area.x as f32) < left + 16.0
            && area.bottom() as f32 > top
            && (area.y as f32) < top + 6.0
    }
}

/// How a fireball sways after it hits the player.
#[derive(Clone, Default)]
struct Recoil {
    direction: Vec2,
    value: f32,
    /// From 1 down to 0.
    left: f32,
    angle: f32,
}

impl Recoil {
    const SECONDS: f32 = 1.2;
    const PER_SECOND: f32 = 2.0;

    fn start(&mut self, direction: Vec2) {
        *self = Recoil {
            direction,
            value: 0.0,
            left: 1.0,
            angle: FRAC_PI_2,
        };
    }

    fn update(&mut self) {
        if self.left <= 0.0 {
            return;
        }
        self.angle = (wide(self.angle) + wide(TAU * Self::PER_SECOND) * wide(DELTA)) as f32;
        let step = wide(1.0 / Self::SECONDS) * wide(DELTA);
        self.left = ((wide(self.left) - step) as f32).max(0.0);
        self.value = wide(self.angle).cos() as f32 * self.left;
    }
}

// ---------------------------------------------------------------------------
// The heart door
// ---------------------------------------------------------------------------

/// A speck that rises behind the door's face.
#[derive(Clone, Copy, Debug)]
pub struct Mote {
    /// Move it by a fifth of the camera's position while the door is shut, and
    /// wrap it round the area it is drawn in.
    pub position: Point,
    speed: f32,
    pub opacity: f32,
}

/// The door that opens for enough crystal hearts. It is two solids, one above
/// its middle and one below. Both crush the player, invincible or not, and
/// sound of [`Gate::SURFACE`] underfoot.
///
/// Farewell's hides at first. It is solid even so, until the player comes near.
/// Then it drops from above and smashes the dash block that fills its way.
#[derive(Clone)]
pub struct Gate {
    /// The left end of the line where it splits.
    pub position: Point,
    pub width: i32,
    pub requires: i32,
    /// How many hearts it has lit so far.
    pub counter: f32,
    pub opened: bool,
    /// How wide open it is, from 0 to 1.
    open: f32,
    /// How far each half goes.
    reach: f32,
    pub top: PlatformId,
    pub bottom: PlatformId,
    /// Heights of the two while shut.
    shut: (f32, f32),
    /// Where the script puts the two this tick, whatever is in the way.
    leap: Option<(f32, f32)>,
    /// Where they then move to, carrying and pushing the player.
    goal: Option<(f32, f32)>,
    /// Waits out of sight for the player.
    pub hidden: bool,
    /// Opacity of the hearts on it.
    pub hearts_opacity: f32,
    /// The dash block it will smash.
    block: Option<Rect>,
    /// How far its edges have scrolled down.
    pub scroll: f32,
    pub mist: Point,
    pub motes: Vec<Mote>,
}

impl Gate {
    pub const SURFACE: i32 = 32;
    /// Pixels between the hearts on it.
    const SPACING: f32 = 12.0;
    /// How far above its place the hidden door starts to drop.
    const DROP: f32 = 240.0;

    /// `player_x` is where the player is as the room loads. The hidden door
    /// shows at once to those who come from beyond it.
    fn load(
        entity: &Entity,
        room: &Room,
        session: &Session,
        world: &mut World,
        random: &mut Random,
        player_x: f32,
    ) -> Gate {
        let at = in_world(entity.position, room);
        let requires = entity.attributes.int("requires").unwrap_or(0);
        let (left, y, width) = (at.x as i32, at.y as i32, entity.width);
        let opened = session.flag(&opened_flag(requires));
        let reach = entity
            .nodes
            .first()
            .map_or(32.0, |node| (in_world(*node, room).y - at.y).abs());
        // They start open rather than move, which would push the player.
        let apart = if opened { reach as i32 } else { 0 };
        let above = room.bounds.y - 32;
        let below = room.bounds.y + room.bounds.height + 32;
        let bottom = Rect::new(left, y + apart, width, below - y);
        let starts_hidden = entity.attributes.bool("startHidden") == Some(true);
        let blocks = room.entities.iter().filter(|it| it.name == "dashBlock");
        let block = blocks
            .map(|it| {
                let at = in_world(it.position, room);
                Rect::new(at.x as i32, at.y as i32, it.width, it.height)
            })
            .find(|block| (opened || starts_hidden) && block.overlaps(bottom));
        let top = world.add_solid(Rect::new(left, above - apart, width, y - above));
        let bottom = world.add_solid(bottom);
        world.set_surface_sound(top, Gate::SURFACE);
        world.set_surface_sound(bottom, Gate::SURFACE);
        Gate {
            position: at,
            width,
            requires,
            counter: if opened { requires as f32 } else { 0.0 },
            opened,
            open: if opened { 1.0 } else { 0.0 },
            reach,
            top,
            bottom,
            shut: (above as f32, at.y),
            leap: None,
            goal: None,
            hidden: starts_hidden && !opened && player_x <= at.x,
            hearts_opacity: 1.0,
            block,
            scroll: 0.0,
            mist: Point::default(),
            motes: (0..50)
                .map(|_| Mote {
                    position: point(
                        random.range(0.0, width as f32),
                        random.range(0.0, room.bounds.height as f32),
                    ),
                    speed: random.range(4.0, 12.0).floor(),
                    opacity: random.range(0.2, 0.6),
                })
                .collect(),
        }
    }

    fn drift(&mut self) {
        if self.opened {
            return;
        }
        let moved = |value: f32, speed: f32| (wide(value) + wide(speed) * wide(DELTA)) as f32;
        self.scroll = moved(self.scroll, 12.0);
        self.mist = point(moved(self.mist.x, -4.0), moved(self.mist.y, -24.0));
        for mote in &mut self.motes {
            mote.position.y = moved(mote.position.y, mote.speed);
        }
    }

    /// Moves the two halves to where the script wants them. Returns whether it
    /// wants them to move, however little.
    fn slide(&mut self, world: &mut World, actions: &mut Vec<Action>) -> bool {
        if let Some((top, bottom)) = self.leap.take() {
            for (id, y) in [(self.top, top), (self.bottom, bottom)] {
                let platform = world.platform_mut(id).expect("the door's halves stay");
                platform.rect.y = y as i32;
            }
        }
        let Some((top, bottom)) = self.goal.take() else {
            return false;
        };
        for (id, goal) in [(self.top, top), (self.bottom, bottom)] {
            let platform = world.platform(id).expect("the door's halves stay");
            let before = platform.rect;
            let amount = goal - (before.y as f32 + platform.remainder[1]);
            let lift = amount / DELTA;
            // It carries no `Actor`: the level moves the player itself.
            let crushed = world.move_platform(id, Axis::Y, amount, lift, &mut []);
            debug_assert!(crushed.is_empty());
            let after = world.platform(id).map_or(before, |platform| platform.rect);
            if after != before {
                actions.push(Action::Effect(Effect::BlockMoved {
                    id,
                    from: before,
                    to: after,
                    lift_speed: (0.0, lift),
                }));
            }
        }
        true
    }

    /// Breaks the dash block once the dropping door reaches it, and throws off
    /// a player who is near.
    fn smash(&mut self, world: &World, player: Option<Body>, actions: &mut Vec<Action>) {
        let bottom = world.platform(self.bottom).expect("the door's halves stay").rect;
        let hits = |block: &mut Rect| {
            bottom.overlaps(*block)
                && world
                    .platforms()
                    .iter()
                    .any(|platform| platform.collidable && platform.rect == *block)
        };
        let Some(block) = self.block.take_if(hits) else {
            return;
        };
        actions.extend([
            shake(0.5),
            Action::Effect(Effect::Freeze(LANDING_FREEZE)),
            Action::Rumble {
                strong: true,
                long: false,
            },
            Action::RemoveDashBlock {
                area: block,
                strike: Some(vec2(bottom.x as f32 + bottom.width as f32 / 2.0, bottom.bottom() as f32)),
            },
        ]);
        if player.is_some_and(|body| (body.x - self.position.x).abs() < 40.0) {
            actions.push(Action::ThrowPlayer);
        }
    }

    /// How far each half has moved from the middle.
    pub fn open_distance(&self) -> f32 {
        self.open * self.reach
    }

    /// The hearts on it: where to centre each, and how full it is from 0 to 1,
    /// which picks one of the images in `objects/heartdoor/icon`.
    pub fn hearts(&self) -> impl Iterator<Item = (Point, f32)> {
        let columns = ((self.width - 8) as f32 / Self::SPACING) as i32;
        let rows = (self.requires as f32 / columns as f32).ceil() as i32;
        (0..self.requires).map(move |index| {
            let (row, column) = (index / columns, index % columns);
            let in_row = columns.min(self.requires - row * columns);
            let place =
                |index: i32, count: i32| (index as f32 + 0.5 - count as f32 / 2.0) * Self::SPACING;
            let apart = match (self.opened, row < rows / 2) {
                (false, _) => 0.0,
                (true, true) => -(self.open_distance() + 8.0),
                (true, false) => self.open_distance() + 8.0,
            };
            let at = point(
                self.position.x + self.width as f32 / 2.0 + place(column, in_row),
                self.position.y + place(row, rows) + apart,
            );
            let lit = part(self.counter, index as f32, index as f32 + 1.0);
            (at, cube_in(lit))
        })
    }
}

fn opened_flag(requires: i32) -> String {
    format!("opened_heartgem_door_{requires}")
}

/// The white line across the screen as the door unlocks.
#[derive(Clone)]
pub struct Slash {
    pub y: f32,
    /// From 1 down to 0. The line is four times as many pixels thick, and
    /// always at least one.
    pub fade: f32,
    /// Added this tick, so it starts on the next. Until then it is hidden.
    fresh: bool,
}

// ---------------------------------------------------------------------------
// Words
// ---------------------------------------------------------------------------

/// A line of the ending, which shows as the player comes near.
#[derive(Clone)]
pub struct Message {
    position: Point,
    pub text: String,
    pub opacity: f32,
}

impl Message {
    /// Text scale.
    pub const SCALE: f32 = 1.25;

    /// Where to centre it on the 1920x1080 screen. It moves a little faster
    /// than the room. Mirror it with the rest of the screen.
    pub fn at(&self, camera: Point) -> Point {
        let along =
            |at: f32, camera: f32, half: f32| (at - camera + (at - (camera + half)) * 0.2) * 6.0;
        point(
            along(self.position.x, camera.x, 160.0),
            along(self.position.y, camera.y, 90.0),
        )
    }

    fn update(&mut self, player: Option<Body>) {
        if let Some(player) = player {
            let far = part((self.position.x - player.x).abs(), 0.0, 128.0);
            self.opacity = cube_in_out(1.0 - far);
        }
    }
}

// ---------------------------------------------------------------------------
// Granny
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct Granny {
    /// The middle of her feet.
    pub position: Point,
    /// Whether to mirror her: she then faces left.
    pub mirrored: bool,
    animation: Animation,
    laugh_ready: bool,
    /// Outside, she waits for the player and leaves for good. Inside, she stays
    /// and talks more than once.
    outside: bool,
    talking: bool,
    /// Outside, she has set off to leave.
    leaving: bool,
}

impl Granny {
    const SPEED: f32 = 40.0;

    /// Her atlas image and frame. Its bottom centre goes on `position`.
    pub fn image(&self) -> Image {
        self.animation.image()
    }

    fn animate(&mut self, actions: &mut Vec<Action>) {
        let changed = self.animation.update();
        // Only the sprite outside was given the sounds of her steps.
        if changed && self.outside && self.animation.plays(&GRANNY_WALK) {
            match self.animation.frame {
                0 | 4 => actions.push(Action::Footstep(point(
                    self.position.x,
                    self.position.y - 4.0,
                ))),
                2 => actions.push(sound("event:/char/granny/cane_tap", self.position)),
                _ => {}
            }
        }
        let laughs = self.animation.plays(&GRANNY_LAUGH) && self.animation.frame == 0;
        if laughs && std::mem::take(&mut self.laugh_ready) {
            actions.push(sound("event:/char/granny/laugh_oneha", self.position));
        }
        if !laughs {
            self.laugh_ready = true;
        }
    }
}

/// Granny's laughter, floating up as letters.
#[derive(Clone)]
pub struct Laughter {
    origin: Point,
    enabled: bool,
    timer: f32,
    count: u32,
    /// How far each has floated, from 0 to 1, and how long, in seconds.
    letters: Vec<(f32, f32)>,
}

impl Laughter {
    const FRAMES: [usize; 16] = [0, 1, 0, 1, 0, 1, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
    const DELAY: f32 = 0.15;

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
                self.letters.push((0.0, 0.0));
                self.count = (self.count + 1) % 3;
                self.timer = if self.count == 0 { 1.5 } else { 0.6 };
            }
        }
        self.letters.retain(|(percent, _)| *percent <= 1.0);
        let seconds = Self::FRAMES.len() as f32 * Self::DELAY;
        for (percent, age) in &mut self.letters {
            *percent += DELTA / seconds;
            *age += DELTA;
        }
    }

    /// Where to centre each image of `characters/oldlady/ha`, and which.
    pub fn letters(&self) -> impl Iterator<Item = (Point, usize)> {
        self.letters.iter().map(|(percent, age)| {
            let at = Point {
                x: self.origin.x + percent * 60.0,
                y: self.origin.y - 10.0 - (percent * 13.0).sin() * 4.0 - percent * 16.0,
            };
            let frame = (age / Self::DELAY) as usize % Self::FRAMES.len();
            (at, Self::FRAMES[frame])
        })
    }
}

/// Lets the player talk to Granny inside.
#[derive(Clone)]
struct Talker {
    enabled: bool,
    /// How long it has been off.
    disabled_time: f32,
    hover_time: f32,
    cooldown: f32,
    hovered: bool,
    lit: bool,
}

impl Talker {
    /// Returns whether the player starts to talk. `shows` is whether the prompt
    /// is on screen, which keeps its look while a scene hides it.
    fn update(&mut self, at: Point, player: Option<Body>, talk: bool, shows: bool) -> bool {
        let area = Rect::new(at.x as i32 - 20, at.y as i32 - 8, 40, 8);
        self.hovered = self.disabled_time < 0.05
            && player.is_some_and(|body| {
                let side = at.x - body.x;
                body.in_control
                    && body.on_ground
                    && body.hitbox.overlaps(area)
                    && (side.abs() <= 16.0 || body.facing.sign() == sign(side))
            });
        if self.hovered {
            self.hover_time += DELTA;
        } else if shows {
            self.hover_time = 0.0;
        }
        let talks = self.hovered && self.cooldown <= 0.0 && talk && self.enabled;
        if talks {
            self.cooldown = 0.1;
        } else if self.hovered {
            self.cooldown -= DELTA;
        }
        if self.enabled {
            self.disabled_time = 0.0;
        } else {
            self.disabled_time += DELTA;
        }
        talks
    }
}

// ---------------------------------------------------------------------------
// The stage
// ---------------------------------------------------------------------------

/// Black that closes over the screen or opens from it.
#[derive(Clone, Copy)]
struct Wipe {
    percent: f32,
    seconds: f32,
    /// To black, not from it.
    closing: bool,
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
        let step = (wide(DELTA) / wide(self.seconds)) as f32;
        self.percent = approach(self.percent, 1.0, step);
    }
}

/// Whom the player's box may touch, in the order that the original asks.
#[derive(Clone, Copy)]
enum Contact {
    Switch(usize),
    Ball(usize),
}

/// Everything the scripts share.
#[derive(Clone)]
struct Stage {
    texts: Option<Rc<Texts>>,
    bounds: maps::Rect,
    input: Input,
    /// The player, unless dead.
    player: Option<Body>,
    /// Whether a wall is just to the left and right of them.
    walls: [bool; 2],

    climate: Climate,
    switches: Vec<Switch>,
    tracks: Vec<Track>,
    /// Those that lead come first.
    balls: Vec<FireBall>,
    contacts: Vec<Contact>,
    gate: Option<Gate>,
    /// Hearts to light on the door.
    hearts: i32,
    slash: Option<Slash>,
    messages: Vec<Message>,

    granny: Option<Granny>,
    laughter: Option<Laughter>,
    talker: Option<Talker>,
    /// How often Granny has talked inside.
    talks: i32,
    /// The door has turned the player away.
    locked_out: bool,
    /// Granny has had her word on it.
    told: bool,

    in_cutscene: bool,
    camera_follows: bool,
    textbox: Option<Textbox>,
    /// The textbox opened this tick, so it starts on the next.
    fresh_textbox: bool,
    zoom: Zoom,
    wipe: Option<Wipe>,

    random: Random,
    actions: Vec<Action>,
    /// Granny's scripts that start on the next tick.
    spawned: Vec<Script>,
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

    fn act(&self, action: Action) {
        self.get().actions.push(action);
    }

    fn sound(&self, event: &'static str, at: Point) {
        self.act(sound(event, at));
    }

    fn gate<T>(&self, change: impl FnOnce(&mut Gate) -> T) -> T {
        change(self.get().gate.as_mut().expect("the script has a door"))
    }

    fn granny<T>(&self, change: impl FnOnce(&mut Granny) -> T) -> T {
        change(self.get().granny.as_mut().expect("the script has Granny"))
    }

    // The player. A death ends the scripts, so here they always live.

    fn body(&self) -> Body {
        self.get().player.expect("scenes end with the player")
    }

    async fn land(&self) {
        while !self.body().on_ground {
            frame().await;
        }
    }

    /// Walks to `x`, or to a wall.
    async fn walk_to(&self, x: i32) {
        let offset = move || x as f32 - self.body().x;
        let side = sign(offset());
        if side == 0 {
            return;
        }
        let facing = if side < 0 {
            Facing::Left
        } else {
            Facing::Right
        };
        let snap = loop {
            if offset() == 0.0 || self.get().wall_beside(side) {
                break None;
            }
            if sign(offset()) != side {
                break Some(x);
            }
            self.act(Action::WalkPlayer(facing));
            frame().await;
        };
        self.act(Action::EndWalk { facing, snap });
    }

    // The view

    /// The focus jumps, which does not show while nothing is zoomed.
    async fn zoom_to(&self, focus: Point) {
        self.get().zoom.focus = focus;
        self.ease_zoom(2.0).await;
    }

    async fn zoom_back(&self) {
        self.ease_zoom(1.0).await;
        self.get().zoom = Zoom::default();
    }

    async fn ease_zoom(&self, to: f32) {
        let from = self.get().zoom.factor;
        let mut progress = 0.0;
        while progress < 1.0 {
            self.get().zoom.factor = lerp(from, to, sine_in_out(progress));
            frame().await;
            progress = (wide(progress) + wide(DELTA) / 0.5) as f32;
        }
        self.get().zoom.factor = to;
    }

    fn start_fade(&self, closing: bool) {
        self.get().wipe = Some(Wipe {
            percent: 0.0,
            seconds: 0.25,
            closing,
        });
    }

    async fn wipe_done(&self) {
        while self.get().wipe.is_some_and(|wipe| wipe.percent < 1.0) {
            frame().await;
        }
    }

    /// Shows one of [`LINES`].
    async fn say(&self, line: usize) {
        {
            let mut stage = self.get();
            let texts = stage.texts.as_ref().expect("Granny has a script");
            stage.textbox = Some(Textbox::new(texts.lines[line].clone()));
            stage.fresh_textbox = true;
        }
        while self.get().textbox.as_ref().is_some_and(Textbox::is_open) {
            frame().await;
        }
        self.get().textbox = None;
    }

    // Granny

    async fn move_granny(&self, x: f32) {
        self.granny(|granny| {
            granny.mirrored = x < granny.position.x;
            granny.animation.play(&GRANNY_WALK);
        });
        let mut speed = 0.0;
        while self.granny(|granny| granny.position.x) != x {
            speed = approach(speed, Granny::SPEED, 160.0 * DELTA);
            let step = speed * DELTA;
            self.granny(|granny| {
                granny.position.x = approach(granny.position.x, x, step);
            });
            frame().await;
        }
        self.granny(|granny| granny.animation.play(&GRANNY_IDLE));
        frame().await;
    }

    /// Granny leaves by the right, while the scene goes on.
    async fn send_granny_off(&self) {
        let edge = {
            let mut stage = self.get();
            if let Some(granny) = &mut stage.granny {
                granny.leaving = true;
            }
            (stage.bounds.x + stage.bounds.width + 16) as f32
        };
        let stage = self.clone();
        let walk = async move { stage.move_granny(edge).await };
        self.get().spawned.push(Box::pin(walk));
        frame().await;
    }
}

// ---------------------------------------------------------------------------
// Scripts
// ---------------------------------------------------------------------------

/// Lights hearts while the player stands before the door, and opens it once
/// all are lit.
async fn open_gate(stage: Shared) {
    const FILL: &str = "event:/game/09_core/frontdoor_heartfill";
    let (at, width, requires) = stage.gate(|gate| (gate.position, gate.width, gate.requires));
    if stage.gate(|gate| gate.hidden) {
        drop_gate(&stage, at).await;
    }
    let target = stage.get().hearts.min(requires) as f32;
    while stage.gate(|gate| gate.counter) < requires as f32 {
        let player = stage.get().player;
        let waits = player.is_some_and(|body| (body.x - at.x).abs() < 80.0 && body.x < at.x);
        let counter = stage.gate(|gate| gate.counter);
        if waits {
            if counter == 0.0 && target > 0.0 {
                stage.sound(FILL, at);
            }
            if target < requires as f32 && !stage.get().locked_out {
                stage.get().locked_out = true;
                stage.act(set_flag(LOCKED_FLAG));
            }
            let lit = approach(counter, target, per_tick(&[requires as f32, 0.8]));
            stage.gate(|gate| gate.counter = lit);
            if lit as i32 != counter as i32 {
                wait(0.1).await;
                if lit < target {
                    stage.sound(FILL, at);
                }
            }
        } else {
            let step = per_tick(&[requires as f32, 4.0]);
            stage.gate(|gate| gate.counter = approach(counter, 0.0, step));
        }
        frame().await;
    }

    wait(0.5).await;
    stage.get().slash = Some(Slash {
        y: at.y,
        fade: 1.0,
        fresh: true,
    });
    stage.act(shake(0.3));
    stage.act(Action::Rumble {
        strong: true,
        long: true,
    });
    stage.act(Action::Flash {
        opacity: 0.5,
        spares_player: false,
    });
    stage.sound("event:/game/09_core/frontdoor_unlock", at);
    stage.gate(|gate| {
        gate.opened = true;
        gate.scroll = 0.0;
    });
    stage.act(set_flag(opened_flag(requires)));
    wait(0.6).await;

    let slide_to = |open| {
        stage.gate(|gate| {
            let (top, bottom) = gate.shut;
            gate.open = open;
            gate.goal = Some((
                lerp(top, top - gate.reach, open),
                lerp(bottom, bottom + gate.reach, open),
            ));
        });
    };
    let mut progress = 0.0;
    while progress < 1.0 {
        stage.act(shake(0.3));
        slide_to(cube_in(progress));
        if progress >= 0.4 && calc::scene_interval(stage.get().input.clock, DELTA, 0.1) {
            shimmer(&stage, width);
        }
        frame().await;
        progress += DELTA;
    }
    slide_to(1.0);
}

/// The hidden door waits for the player, drops into place and shows its hearts.
async fn drop_gate(stage: &Shared, at: Point) {
    loop {
        frame().await;
        let player = stage.get().player;
        if player.is_some_and(|body| (body.x - at.x).abs() < 100.0) {
            break;
        }
    }
    stage.sound("event:/new_content/game/10_farewell/heart_door", at);
    let (top, bottom) = stage.gate(|gate| {
        gate.hidden = false;
        gate.hearts_opacity = 0.0;
        gate.leap = Some((gate.shut.0 - Gate::DROP, gate.shut.1 - Gate::DROP));
        gate.shut
    });
    let mut progress: f32 = 0.0;
    while progress < 1.0 {
        let fallen = cube_in(progress);
        stage.gate(|gate| {
            gate.goal = Some((
                lerp(top - Gate::DROP, top, fallen),
                lerp(bottom - Gate::DROP, bottom, fallen),
            ));
        });
        frame().await;
        progress = (wide(progress) + wide(DELTA) * wide(1.2)) as f32;
    }
    // The last stretch is a jump, which neither carries nor crushes.
    stage.gate(|gate| gate.leap = Some(gate.shut));
    stage.act(shake(0.5));
    stage.act(Action::Effect(Effect::Freeze(LANDING_FREEZE)));
    while stage.gate(|gate| gate.hearts_opacity) < 1.0 {
        stage.gate(|gate| {
            gate.hearts_opacity = approach(gate.hearts_opacity, 1.0, per_tick(&[2.0]));
        });
        frame().await;
    }
    wait(0.6).await;
}

/// Sparks fall and rise from the door's two edges.
fn shimmer(stage: &Shared, width: i32) {
    let (at, open) = stage.gate(|gate| (gate.position, gate.open_distance()));
    let edges = [(-open - 2.0, -FRAC_PI_2), (open + 2.0, FRAC_PI_2)];
    for x in (4..width).step_by(4) {
        for (y, angle) in edges {
            stage.act(Action::Particles {
                kind: Particle::Shimmer,
                count: 1,
                at: point(at.x + x as f32 + 1.0, at.y + y),
                spread: point(2.0, 2.0),
                angle: Some(angle),
            });
        }
    }
}

/// Granny shows the way in.
async fn meet_outside(stage: Shared) {
    stage.act(Action::StartDummy);
    stage.land().await;
    let x = stage.granny(|granny| {
        granny.mirrored = true;
        granny.position.x
    });
    nested(stage.walk_to(x as i32 - 16)).await;
    wait(0.5).await;
    nested(stage.zoom_to(point(200.0, 110.0))).await;
    nested(stage.say(0)).await;
    nested(stage.zoom_back()).await;
    stage.granny(|granny| granny.mirrored = false);
    if !stage.granny(|granny| granny.leaving) {
        nested(stage.send_granny_off()).await;
    }
    let edge = {
        let bounds = stage.get().bounds;
        (bounds.x + bounds.width + 8) as f32
    };
    while stage.granny(|granny| granny.position.x) < edge {
        frame().await;
    }
    stage.get().end_scene();
}

async fn talk_inside(stage: Shared) {
    stage.act(Action::StartDummy);
    stage.act(Action::SetDashes(1));
    stage.get().camera_follows = true;
    stage.land().await;
    let x = stage.granny(|granny| granny.position.x);
    nested(stage.walk_to(x as i32 - 16)).await;
    stage.act(Action::FacePlayer(Facing::Right));
    let (focus, line) = {
        let mut stage = stage.get();
        stage.camera_follows = false;
        let line = if stage.asks_about_door() {
            LINE_LOCKED
        } else {
            1 + stage.talks as usize
        };
        (point(x - 8.0 - stage.input.camera_x, 110.0), line)
    };
    if line == 1 {
        wait(0.5).await;
    }
    stage.granny(|granny| granny.mirrored = true);
    if line == 1 {
        wait(0.25).await;
    }
    nested(stage.zoom_to(focus)).await;
    nested(stage.say(line)).await;
    nested(stage.zoom_back()).await;
    stage.get().end_scene();
}

/// What the `{trigger}`s of Granny's lines do.
async fn run_cue(stage: Shared, outside: bool, index: usize) {
    match (outside, index) {
        (true, 0) => {
            let x = stage.granny(|granny| granny.position.x) + 8.0;
            nested(stage.move_granny(x)).await;
        }
        (true, _) => stage.send_granny_off().await,
        (false, index) => {
            let clip = if index == 0 {
                &GRANNY_LAUGH
            } else {
                &GRANNY_IDLE
            };
            stage.granny(|granny| granny.animation.play(clip));
            frame().await;
        }
    }
}

/// Fades to black, ends the scene and fades back in.
async fn skip(stage: Shared) {
    // The black first closes in on the next tick.
    frame().await;
    stage.start_fade(true);
    stage.wipe_done().await;
    frame().await;
    {
        let mut stage = stage.get();
        stage.end_scene();
        // The pause menu still offers no retry until the room shows again.
        stage.in_cutscene = true;
        stage.zoom = Zoom::default();
    }
    stage.start_fade(false);
    nested(stage.wipe_done()).await;
    let mut stage = stage.get();
    stage.wipe = None;
    stage.in_cutscene = false;
}

/// The textbox's view of the scene that talks through it.
struct Talk<'a> {
    stage: &'a Shared,
    outside: bool,
    running: &'a mut Option<Script>,
    portraits: &'a mut dyn Portraits,
}

impl Host for Talk<'_> {
    fn continue_pressed(&self) -> bool {
        self.stage.get().input.confirm
    }

    fn trigger_count(&self) -> usize {
        2
    }

    fn step_trigger(&mut self, index: usize) -> bool {
        let start = || -> Script { Box::pin(run_cue(self.stage.clone(), self.outside, index)) };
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
    fn look(&mut self, player: &Player, world: &World) {
        if player.state() == State::Dead {
            self.player = None;
            return;
        }
        let hitbox = to_solid(player.hitbox());
        let center = player.center();
        self.walls = [-1, 1].map(|side| world.solid_at(hitbox.offset(side, 0)).is_some());
        self.player = Some(Body {
            x: player.position().0 as f32,
            hitbox,
            center: point(center.x, center.y),
            facing: player.facing,
            on_ground: world.ground_below(hitbox, 1, true).is_some(),
            in_control: player.state() == State::Normal,
        });
    }

    fn wall_beside(&self, side: i32) -> bool {
        self.walls[usize::from(side > 0)]
    }

    fn set_mode(&mut self, mode: CoreMode, lasts: bool) {
        if self.climate.mode == mode {
            return;
        }
        self.climate.mode = mode;
        self.actions.push(Action::ChangeMode { mode, lasts });
        let cold = mode == CoreMode::Cold;
        for switch in &mut self.switches {
            switch.follow(cold);
        }
        let player = self.player;
        for ball in &mut self.balls {
            ball.ice = cold;
            if !ball.broken {
                ball.look(&mut self.random);
            }
            if ball.leads {
                let track = &mut self.tracks[ball.track];
                let at = player.map_or(ball.position, |body| track.sound_at(body.center));
                track.follow(ball.track, cold, at, &mut self.actions);
            }
        }
    }

    /// The balls that lead, the door and the messages, in that order.
    fn update_middle(&mut self) {
        self.move_balls(true);
        for message in &mut self.messages {
            message.update(self.player);
        }
    }

    fn move_balls(&mut self, leads: bool) {
        for ball in self.balls.iter_mut().filter(|ball| ball.leads == leads) {
            let track = &self.tracks[ball.track];
            ball.update(track, &mut self.random);
            if leads {
                self.actions
                    .extend(track.move_sound(ball.track, self.player));
            }
            let (kind, interval) = if ball.ice {
                (Particle::IceTrail, 0.08)
            } else {
                (Particle::FireTrail, 0.05)
            };
            if !ball.broken && calc::scene_interval(self.input.clock, DELTA, interval) {
                self.actions.push(Action::Particles {
                    kind,
                    count: 1,
                    at: ball.position,
                    spread: point(4.0, 4.0),
                    angle: None,
                });
            }
        }
    }

    fn use_switch(&mut self, index: usize) {
        let switch = &mut self.switches[index];
        if !switch.works() || switch.cooldown > 0.0 {
            return;
        }
        let (at, lasts) = (switch.position, switch.lasts);
        switch.cooldown = 1.0;
        let (mode, event) = if self.climate.mode == CoreMode::Cold {
            (CoreMode::Hot, "event:/game/09_core/switch_to_hot")
        } else {
            (CoreMode::Cold, "event:/game/09_core/switch_to_cold")
        };
        self.set_mode(mode, lasts);
        self.actions.push(sound(event, at));
        if !self.switches[index].works() {
            self.actions
                .push(sound("event:/game/09_core/switch_dies", at));
        }
        self.actions.push(Action::Rumble {
            strong: false,
            long: false,
        });
        self.actions.push(Action::Flash {
            opacity: 0.15,
            spares_player: true,
        });
        self.actions.push(Action::Effect(Effect::Freeze(0.05)));
    }

    /// Returns whether the player dies. They have their hurtbox on.
    fn hit_ball<W: player::World>(
        &mut self,
        index: usize,
        player: &mut Player,
        world: &mut W,
    ) -> bool {
        let ball = &mut self.balls[index];
        let feet = |player: &Player| to_solid(player.hitbox()).bottom() as f32;
        let too_low = |player: &Player| feet(player) > ball.position.y + FireBall::TOP;
        if ball.broken {
            return false;
        }
        if ball.overlaps(to_solid(player.hitbox()))
            && (!ball.ice || too_low(player))
            && !self.input.invincible
        {
            let center = player.center();
            let away = unit(vec2(center.x - ball.position.x, center.y - ball.position.y));
            ball.recoil.start(away);
            self.actions.push(Action::Effect(Effect::Kill {
                direction: (away.x, away.y),
            }));
            return true;
        }
        if ball.ice
            && ball.is_under(to_solid(player.hitbox()))
            && !too_low(player)
            && player.speed.y >= 0.0
        {
            self.actions
                .push(sound("event:/game/09_core/iceball_break", ball.position));
            ball.animation.play(&SHATTER);
            ball.broken = true;
            player.bounce(world, (ball.position.y - 2.0).trunc());
            self.actions.push(Action::Particles {
                kind: Particle::IceBreak,
                count: 18,
                at: ball.position,
                spread: point(6.0, 6.0),
                angle: None,
            });
        }
        false
    }

    fn update_slash(&mut self) {
        let Some(slash) = &mut self.slash else {
            return;
        };
        if std::mem::take(&mut slash.fresh) {
            return;
        }
        if slash.fade == 0.0 {
            // It showed for a last time, as thin as it gets.
            self.slash = None;
            return;
        }
        slash.fade = approach(slash.fade, 0.0, DELTA);
        if slash.fade > 0.0 {
            return;
        }
        let door = self.gate.as_ref();
        self.actions.extend(door.map(|gate| Action::ShatterLine {
            y: gate.position.y,
            from: gate.position.x,
            to: gate.position.x + gate.width as f32,
        }));
    }

    fn asks_about_door(&self) -> bool {
        self.locked_out && !self.told
    }

    /// Whether Granny has begun to talk and may say more when asked.
    fn may_talk(&self) -> bool {
        (1..MAX_TALKS).contains(&self.talks) || self.asks_about_door()
    }

    /// Ends Granny's scene, watched or skipped, and hands the player back.
    fn end_scene(&mut self) {
        self.in_cutscene = false;
        self.camera_follows = false;
        self.actions.push(Action::EndDummy);
        let Some(granny) = &mut self.granny else {
            return;
        };
        if granny.outside {
            self.actions.push(set_flag(OUTSIDE_FLAG));
            self.granny = None;
            return;
        }
        granny.animation.play(&GRANNY_IDLE);
        granny.talking = false;
        if self.asks_about_door() {
            self.told = true;
            self.actions.push(set_flag(LOCKED_DONE_FLAG));
        } else {
            self.talks += 1;
            self.actions
                .push(Action::SetCounter(TALKS_COUNTER, self.talks));
        }
    }

    /// Returns whether the player starts to talk to her.
    fn update_talker(&mut self) -> bool {
        let enabled = self.may_talk();
        let shows =
            enabled && !self.in_cutscene && self.textbox.is_none() && self.player.is_some();
        let (Some(talker), Some(granny)) = (&mut self.talker, &self.granny) else {
            return false;
        };
        talker.enabled = enabled;
        let talks = talker.update(granny.position, self.player, self.input.talk, shows);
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
}

impl Track {
    /// Starts its sound at `at`, or stops it, with the temperature.
    fn follow(&mut self, track: usize, cold: bool, at: Point, actions: &mut Vec<Action>) {
        if self.plays_sound == !cold {
            return;
        }
        self.plays_sound = !cold;
        actions.push(if cold {
            Action::StopFireSound(track)
        } else {
            Action::StartFireSound { track, at }
        });
    }

    fn move_sound(&self, track: usize, player: Option<Body>) -> Option<Action> {
        let player = player.filter(|_| self.plays_sound)?;
        let at = self.sound_at(player.center);
        Some(Action::MoveFireSound { track, at })
    }
}

fn to_solid(rect: player::Rect) -> Rect {
    Rect::new(rect.x, rect.y, rect.width, rect.height)
}

// ---------------------------------------------------------------------------
// The room
// ---------------------------------------------------------------------------

pub struct Core {
    pub(crate) launch: Option<crate::farewell::Farewell>,
    stage: Shared,
    /// Of the things at the player's depth, the original moves the oldest
    /// first. The player is newer than what the map holds unless they walk in.
    /// The fireballs behind those that lead are added last, but the end of the
    /// respawn burst makes the player the newest again.
    arrival: Arrival,
    gate_script: Option<Script>,
    granny_scripts: Vec<Script>,
    /// The `{trigger}` that the textbox waits for.
    cue: Option<Script>,
    skip: Option<Script>,
}

impl Core {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        let stage = &mut *self.stage.get();
        tour.all("fire ball", stage.balls.iter_mut().map(|it| &mut it.position));
        tour.all("core granny", stage.granny.iter_mut().map(|it| &mut it.position));
    }

    /// A copy with a stage of its own. Scripts do not come along: see
    /// [`crate::runtime::copy_whole`].
    pub(crate) fn copy(&self) -> Core {
        Core {
            launch: self.launch.as_ref().map(crate::farewell::Farewell::copy),
            stage: self.stage.copy(),
            arrival: self.arrival.clone(),
            gate_script: self.gate_script.clone(),
            granny_scripts: self.granny_scripts.clone(),
            cue: self.cue.clone(),
            skip: self.skip.clone(),
        }
    }

    /// Sets up a room of any side. `before` is the last room's
    /// [`Core::climate`], or the default when the level starts. Adds the door
    /// to `world`, so call this before listing the room's platforms. Do what
    /// [`Core::take_actions`] returns before the room shows. `player_x` is where
    /// the player is by then.
    ///
    /// Farewell uses the door and fireballs without the Core's dialogue.
    pub fn load(
        room: &Room,
        save: &SaveData,
        before: Climate,
        world: &mut World,
        texts: Option<Rc<Texts>>,
        arrival: Arrival,
        player_x: f32,
    ) -> Result<Core, String> {
        let session = save.session();
        let mut stage = Stage {
            texts,
            bounds: room.bounds,
            input: Input::default(),
            player: None,
            walls: [false; 2],
            climate: before,
            switches: Vec::new(),
            tracks: Vec::new(),
            balls: Vec::new(),
            contacts: Vec::new(),
            gate: None,
            hearts: save.total_heart_gems() as i32,
            slash: None,
            messages: Vec::new(),
            granny: None,
            laughter: None,
            talker: None,
            talks: session.counter(TALKS_COUNTER),
            locked_out: session.flag(LOCKED_FLAG),
            told: session.flag(LOCKED_DONE_FLAG),
            in_cutscene: false,
            camera_follows: false,
            textbox: None,
            fresh_textbox: false,
            zoom: Zoom::default(),
            wipe: None,
            random: Random(0x9E37_79B9),
            actions: Vec::new(),
            spawned: Vec::new(),
        };
        // Nothing is there yet to follow it.
        stage.set_mode(session.core_mode, false);
        for entity in &room.entities {
            stage.add(entity, room, save, world, player_x)?;
        }
        stage.add_followers(room);

        let shut = stage.gate.as_ref().is_some_and(|gate| !gate.opened);
        let stage = Shared(Rc::new(RefCell::new(stage)));
        Ok(Core {
            launch: None,
            gate_script: shut.then(|| -> Script { Box::pin(open_gate(stage.clone())) }),
            stage,
            arrival,
            granny_scripts: Vec::new(),
            cue: None,
            skip: None,
        })
    }

    /// What [`Core::load`] and [`Core::set_mode`] leave to do.
    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.stage.get().actions)
    }

    /// Changes the temperature, as a switch does. `lasts` as in
    /// [`Action::ChangeMode`].
    pub fn set_mode(&mut self, mode: CoreMode, lasts: bool) {
        self.stage.get().set_mode(mode, lasts);
    }

    /// Switches and Granny, and more if the level put the player in the room.
    pub fn before_player(
        &mut self,
        input: Input,
        player: &Player,
        world: &mut World,
    ) -> Vec<Action> {
        if player.state() == State::Dead {
            self.abandon_scene();
        }
        {
            let stage = &mut *self.stage.get();
            stage.input = input;
            stage.look(player, world);
            for switch in &mut stage.switches {
                switch.animation.update();
                if switch.cooldown > 0.0 {
                    switch.cooldown -= DELTA;
                }
            }
        }
        self.update_granny();
        if self.arrival != Arrival::WalksIn {
            self.update_middle(world);
        }
        if self.arrival == Arrival::Respawns {
            self.stage.get().move_balls(false);
        }
        self.take_actions()
    }

    /// Lets the player touch the switches and fireballs. `player` must be alive
    /// and in none of the states in which the original touches nothing. They
    /// may bounce off a ball at once.
    pub fn touch<W: player::World>(&mut self, player: &mut Player, world: &mut W) -> Vec<Action> {
        let stage = &mut *self.stage.get();
        player.touch(|player| {
            // A sound that starts here goes by the smaller box they now have.
            if let Some(body) = &mut stage.player {
                let center = player.center();
                body.center = point(center.x, center.y);
            }
            for index in 0..stage.contacts.len() {
                match stage.contacts[index] {
                    Contact::Switch(index) => {
                        let area = stage.switches[index].area();
                        if area.overlaps(to_solid(player.hitbox())) {
                            stage.use_switch(index);
                        }
                    }
                    Contact::Ball(index) => {
                        if stage.hit_ball(index, player, world) {
                            break;
                        }
                    }
                }
            }
        });
        std::mem::take(&mut stage.actions)
    }

    /// Whatever moves after the player. `portraits` hears from the textbox only
    /// while one is on screen.
    pub fn update(
        &mut self,
        player: &Player,
        world: &mut World,
        portraits: &mut dyn Portraits,
    ) -> Vec<Action> {
        if let Some(skip) = &mut self.skip {
            if resume(skip) {
                self.skip = None;
            }
            if let Some(wipe) = &mut self.stage.get().wipe {
                wipe.update();
            }
            return self.take_actions();
        }
        self.stage.get().look(player, world);
        if self.arrival == Arrival::WalksIn {
            self.update_middle(world);
        }
        {
            let stage = &mut *self.stage.get();
            if self.arrival != Arrival::Respawns {
                stage.move_balls(false);
            }
            let frost = if stage.climate.mode == CoreMode::Cold {
                1.0
            } else {
                0.0
            };
            stage.climate.frost = approach(stage.climate.frost, frost, 4.0 * DELTA);
            if let Some(laughter) = &mut stage.laughter {
                laughter.update();
            }
            stage.update_slash();
        }
        self.update_textbox(portraits);
        self.take_actions()
    }

    /// Call this each tick while the player walks in from another room. Only
    /// the sound of the fire moves.
    pub fn update_transition(&mut self, player: &Player) -> Vec<Action> {
        let center = player.center();
        let stage = &mut *self.stage.get();
        for (index, track) in stage.tracks.iter().enumerate() {
            if track.plays_sound {
                let at = track.sound_at(point(center.x, center.y));
                stage
                    .actions
                    .push(Action::MoveFireSound { track: index, at });
            }
        }
        std::mem::take(&mut stage.actions)
    }

    fn update_middle(&mut self, world: &mut World) {
        self.stage.get().update_middle();
        if self.gate_script.as_mut().is_some_and(resume) {
            self.gate_script = None;
        }
        let stage = &mut *self.stage.get();
        if let Some(gate) = &mut stage.gate {
            if gate.slide(world, &mut stage.actions) {
                gate.smash(world, stage.player, &mut stage.actions);
            }
            gate.drift();
        }
    }

    fn update_granny(&mut self) {
        {
            let stage = &mut *self.stage.get();
            self.granny_scripts.append(&mut stage.spawned);
            let Some(granny) = &mut stage.granny else {
                return;
            };
            let near = stage.player.is_some_and(|body| {
                if granny.outside {
                    body.x > granny.position.x - 48.0
                } else {
                    stage.talks == 0 && (body.x - granny.position.x).abs() < 48.0
                }
            });
            if near && !granny.talking {
                granny.talking = true;
                stage.in_cutscene = true;
                self.granny_scripts.push(if granny.outside {
                    Box::pin(meet_outside(self.stage.clone()))
                } else {
                    Box::pin(talk_inside(self.stage.clone()))
                });
            }
            if let Some(laughter) = &mut stage.laughter {
                laughter.enable(granny.animation.plays(&GRANNY_LAUGH));
            }
            granny.animate(&mut stage.actions);
            if stage.update_talker() {
                stage.in_cutscene = true;
                if let Some(granny) = &mut stage.granny {
                    granny.talking = true;
                }
                stage
                    .spawned
                    .push(Box::pin(talk_inside(self.stage.clone())));
            }
        }
        // Those that walk her away go with her.
        let stage = &self.stage;
        self.granny_scripts
            .retain_mut(|script| stage.get().granny.is_some() && !resume(script));
    }

    fn update_textbox(&mut self, portraits: &mut dyn Portraits) {
        // The cues change the stage, so the box leaves it meanwhile.
        let (mut textbox, outside) = {
            let stage = &mut *self.stage.get();
            if std::mem::take(&mut stage.fresh_textbox) {
                return;
            }
            let outside = stage.granny.as_ref().is_some_and(|granny| granny.outside);
            let Some(textbox) = stage.textbox.take() else {
                return;
            };
            (textbox, outside)
        };
        let mut talk = Talk {
            stage: &self.stage,
            outside,
            running: &mut self.cue,
            portraits,
        };
        textbox.update(DELTA, DELTA, &mut talk);
        self.stage.get().textbox = Some(textbox);
    }

    /// The level will load the room again. Until then nobody talks.
    fn abandon_scene(&mut self) {
        self.stop_scene();
        let mut stage = self.stage.get();
        stage.in_cutscene = false;
        stage.camera_follows = false;
    }

    fn stop_scene(&mut self) {
        self.granny_scripts.clear();
        self.cue = None;
        let mut stage = self.stage.get();
        stage.spawned.clear();
        stage.textbox = None;
    }

    /// Starts to skip Granny's scene, as the pause menu offers. Returns false
    /// if there is none.
    pub fn skip_cutscene(&mut self) -> bool {
        if self.skip.is_some() || !self.stage.get().in_cutscene {
            return false;
        }
        self.stop_scene();
        self.skip = Some(Box::pin(skip(self.stage.clone())));
        true
    }

    // What the level asks each tick

    pub fn climate(&self) -> Climate {
        self.stage.get().climate
    }

    /// Whether the camera follows a player whom a scene moves.
    pub fn camera_follows(&self) -> bool {
        self.stage.get().camera_follows
    }

    /// The pause menu then offers a skip, not a retry.
    pub fn in_cutscene(&self) -> bool {
        self.stage.get().in_cutscene
    }

    pub fn skipping(&self) -> bool {
        self.skip.is_some()
    }

    /// Whether the player stands where they can talk to Granny. While Talk is
    /// pressed there, they must neither dash nor jump. Ask after
    /// [`Core::before_player`].
    pub fn can_talk(&self) -> bool {
        let stage = self.stage.get();
        stage.talker.as_ref().is_some_and(|talker| talker.hovered)
    }

    // For drawing. Each borrows the stage, so let go before the next update.

    pub fn prompt(&self) -> Option<Prompt> {
        let stage = self.stage.get();
        let talker = stage.talker.as_ref().filter(|talker| talker.enabled)?;
        let at = stage.granny.as_ref()?.position;
        Some(Prompt {
            at: point(at.x, at.y - 24.0),
            is_lit: talker.lit,
        })
    }

    pub fn zoom(&self) -> Zoom {
        self.stage.get().zoom
    }

    /// Opacity of the black over everything.
    pub fn darkness(&self) -> f32 {
        self.stage.get().wipe.map_or(0.0, Wipe::opacity)
    }

    pub fn draw_with<T>(&self, draw: impl FnOnce(Cast<'_>) -> T) -> T {
        let stage = self.stage.get();
        draw(Cast {
            switches: &stage.switches,
            granny: stage.granny.as_ref(),
            gate: stage.gate.as_ref(),
            balls: &stage.balls,
            laughter: stage.laughter.as_ref(),
            slash: stage.slash.as_ref().filter(|slash| slash.fade < 1.0),
            messages: &stage.messages,
            textbox: stage.textbox.as_ref(),
        })
    }
}

/// What [`Core::draw_with`] shows, back to front. The player goes between
/// Granny and the door.
#[derive(Clone, Copy)]
pub struct Cast<'a> {
    pub switches: &'a [Switch],
    pub granny: Option<&'a Granny>,
    pub gate: Option<&'a Gate>,
    pub balls: &'a [FireBall],
    pub laughter: Option<&'a Laughter>,
    pub slash: Option<&'a Slash>,
    pub messages: &'a [Message],
    pub textbox: Option<&'a Textbox>,
}

impl Stage {
    fn add(
        &mut self,
        entity: &Entity,
        room: &Room,
        save: &SaveData,
        world: &mut World,
        player_x: f32,
    ) -> Result<(), String> {
        let at = in_world(entity.position, room);
        let cold = self.climate.mode == CoreMode::Cold;
        match entity.name.as_str() {
            "coreModeToggle" => {
                self.contacts.push(Contact::Switch(self.switches.len()));
                self.switches.push(Switch::load(entity, at, cold));
            }
            "fireBall" => {
                if entity.nodes.is_empty() {
                    return Err(format!("fireBall {} needs a node to go to", entity.id));
                }
                self.tracks.push(Track::load(entity, at, room));
                self.add_ball(entity, self.tracks.len() - 1, 0);
            }
            "heartGemDoor" => {
                let session = save.session();
                let gate = Gate::load(entity, room, session, world, &mut self.random, player_x);
                // It has been here before, or shows at once.
                if let Some(area) = gate.block.filter(|_| !gate.hidden) {
                    self.actions.push(Action::RemoveDashBlock {
                        area,
                        strike: None,
                    });
                }
                if save.cheat_mode {
                    self.hearts = gate.requires;
                }
                self.gate = Some(gate);
            }
            "coreMessage" => {
                let line = entity.attributes.int("line").unwrap_or(0) as usize;
                let text = self.texts.as_ref().and_then(|texts| texts.ending.get(line));
                self.messages.push(Message {
                    position: at,
                    text: text.ok_or("the ending has too few lines")?.clone(),
                    opacity: 0.0,
                });
            }
            "npc" => match entity.attributes.text("npc").as_deref() {
                Some("granny_09_outside") if !save.session().flag(OUTSIDE_FLAG) => {
                    self.add_granny(at, true);
                }
                Some("granny_09_inside") => self.add_granny(at, false),
                _ => {}
            },
            _ => {}
        }
        Ok(())
    }

    /// The rest of each track's balls, which the original adds once the whole
    /// room is there.
    fn add_followers(&mut self, room: &Room) {
        let entities = room.entities.iter().filter(|it| it.name == "fireBall");
        for (track, entity) in entities.enumerate() {
            for index in 1..entity.attributes.int("amount").unwrap_or(1) {
                self.add_ball(entity, track, index);
            }
        }
    }

    fn add_ball(&mut self, entity: &Entity, track: usize, index: i32) {
        let amount = entity.attributes.int("amount").unwrap_or(1) as f32;
        let offset = entity.attributes.float("offset").unwrap_or(0.0);
        let first = index as f32 / amount;
        let percent = (wide(first) + 1.0 / wide(amount) * wide(offset)) as f32 % 1.0;
        let leads = index == 0;
        let ice = self.climate.mode == CoreMode::Cold
            || entity.attributes.bool("notCoreMode") == Some(true);
        let position = self.tracks[track].at(percent);
        if leads {
            self.tracks[track].follow(track, ice, position, &mut self.actions);
        }
        self.contacts.push(Contact::Ball(self.balls.len()));
        self.balls.push(FireBall {
            position,
            track,
            leads,
            percent,
            pace: if ice { 0.0 } else { 1.0 },
            ice,
            broken: false,
            animation: Animation::starting_anywhere(
                if ice { &ICE } else { &FIRE },
                &mut self.random,
            ),
            recoil: Recoil::default(),
        });
    }

    fn add_granny(&mut self, at: Point, outside: bool) {
        self.granny = Some(Granny {
            position: at,
            mirrored: false,
            animation: Animation::new(&GRANNY_IDLE),
            laugh_ready: true,
            outside,
            talking: false,
            leaving: false,
        });
        self.laughter = Some(Laughter {
            origin: point(at.x + 8.0, at.y - 4.0),
            enabled: false,
            timer: 0.0,
            count: 0,
            letters: Vec::new(),
        });
        self.talker = (!outside).then_some(Talker {
            enabled: false,
            disabled_time: 0.0,
            hover_time: 0.0,
            cooldown: 0.0,
            hovered: false,
            lit: false,
        });
    }
}

// ---------------------------------------------------------------------------
// The opening text
// ---------------------------------------------------------------------------

/// The lines on black before the chapter. Show it when the A-Side starts from
/// the beginning, but not for a continued save. The overworld's snow goes on
/// behind it, and there is no sound but the menu's.
#[derive(Clone)]
pub struct Vignette {
    page: Rc<RefCell<Page>>,
    script: Option<Script>,
    paused: bool,
    /// How visible the menu is, from 0 to 1. The text makes way for it.
    menu: f32,
    menu_backdrop: f32,
    leaving: Option<Leaving>,
}

struct Page {
    text: Text,
    /// Index of the page's first node, or the node count after the last page.
    start: usize,
    opacity: f32,
}

#[derive(Clone)]
struct Leaving {
    wipe: Wipe,
    /// Ticks from full black until it leaves.
    hold: u32,
    then: Option<VignetteAction>,
}

impl Vignette {
    pub fn new(texts: &Texts) -> Vignette {
        let page = Rc::new(RefCell::new(Page {
            text: texts.intro.clone(),
            start: 0,
            opacity: 0.0,
        }));
        Vignette {
            script: Some(Box::pin(show_pages(page.clone()))),
            page,
            paused: false,
            menu: 0.0,
            menu_backdrop: 0.0,
            leaving: None,
        }
    }

    /// Runs one tick. `pause` is true on the tick that pause goes down. While
    /// [`Vignette::paused`], show the menu, and pass what it gives this tick as
    /// `choice`. Cancel and pause in the menu mean [`VignetteChoice::Resume`].
    ///
    /// Returns at most a menu sound, [`VignetteAction::StartChapter`] or
    /// [`VignetteAction::ReturnToMap`].
    pub fn update(
        &mut self,
        pause: bool,
        choice: Option<VignetteChoice>,
    ) -> Option<VignetteAction> {
        let action = if self.paused {
            choice.and_then(|choice| self.choose(choice))
        } else if let Some(leaving) = &mut self.leaving {
            if leaving.wipe.percent < 1.0 {
                leaving.wipe.update();
                let mut page = self.page.borrow_mut();
                page.opacity = page.opacity.min(1.0 - leaving.wipe.percent);
                None
            } else if leaving.hold > 0 {
                leaving.hold -= 1;
                None
            } else {
                // Stay black, and say it once.
                leaving.then.take()
            }
        } else {
            self.show(pause)
        };
        let shown = if self.paused { 1.0 } else { 0.0 };
        self.menu = approach(self.menu, shown, DELTA * 8.0);
        self.menu_backdrop = approach(self.menu_backdrop, shown * 0.6, DELTA * 3.0);
        action
    }

    fn show(&mut self, pause: bool) -> Option<VignetteAction> {
        if self.script.as_mut().is_some_and(resume) {
            self.leave(VignetteAction::StartChapter);
        } else if pause {
            self.paused = true;
            return Some(VignetteAction::PlaySound("event:/ui/game/pause"));
        }
        None
    }

    fn choose(&mut self, choice: VignetteChoice) -> Option<VignetteAction> {
        self.paused = false;
        match choice {
            VignetteChoice::Resume => {
                return Some(VignetteAction::PlaySound("event:/ui/game/unpause"));
            }
            VignetteChoice::Skip => self.leave(VignetteAction::StartChapter),
            VignetteChoice::Quit => self.leave(VignetteAction::ReturnToMap),
        }
        None
    }

    fn leave(&mut self, then: VignetteAction) {
        self.script = None;
        self.leaving = Some(Leaving {
            wipe: Wipe {
                percent: 0.0,
                seconds: 0.5,
                closing: true,
            },
            hold: 1,
            then: Some(then),
        });
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    /// Opacity of the black behind the menu.
    pub fn menu_backdrop(&self) -> f32 {
        self.menu_backdrop
    }

    /// Opacity of the black over everything.
    pub fn darkness(&self) -> f32 {
        let leaving = self.leaving.as_ref();
        leaving.map_or(0.0, |leaving| leaving.wipe.opacity())
    }

    /// Passes `draw` the page's nodes, to centre on the screen, and an opacity
    /// to multiply each glyph's fade by. Does nothing between pages.
    pub fn draw_with(&self, draw: impl FnOnce(&[Node], f32)) {
        let page = self.page.borrow();
        let opacity = page.opacity * (1.0 - self.menu);
        let nodes = &page.text.nodes[page.start..page.text.next_page_start(page.start)];
        if opacity > 0.0 && !nodes.is_empty() {
            draw(nodes, opacity);
        }
    }
}

/// Fades each page in letter by letter over a second, holds it and fades it.
async fn show_pages(shown: Rc<RefCell<Page>>) {
    wait(1.0).await;
    loop {
        let (nodes, step) = {
            let mut page = shown.borrow_mut();
            page.opacity = 1.0;
            let nodes = page.start..page.text.next_page_start(page.start);
            let glyphs = page.text.nodes[nodes.clone()]
                .iter()
                .filter(|node| matches!(node, Node::Glyph(_)))
                .count();
            (nodes, wide(DELTA) / wide(1.0 / glyphs as f32))
        };
        for index in nodes.clone() {
            loop {
                if let Node::Glyph(glyph) = &mut shown.borrow_mut().text.nodes[index] {
                    glyph.fade = ((wide(glyph.fade) + step) as f32).min(1.0);
                    if glyph.fade == 1.0 {
                        break;
                    }
                } else {
                    break;
                }
                frame().await;
            }
        }
        wait(2.5).await;
        while shown.borrow().opacity > 0.0 {
            shown.borrow_mut().opacity -= DELTA;
            frame().await;
        }
        let ended = {
            let mut page = shown.borrow_mut();
            page.opacity = 0.0;
            page.start = nodes.end;
            nodes.end >= page.text.nodes.len()
        };
        wait(0.5).await;
        if ended {
            return;
        }
    }
}
