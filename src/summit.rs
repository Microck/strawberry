//! The Summit's story: the launches from one part of the mountain to the next,
//! Badeline's orbs that lead up to them, the height that shows on arrival, and
//! the talk at the top.
//!
//! [`Summit`] is all of this for one room. Make a new one with
//! [`Summit::load`] whenever a room loads. Then, every tick that is not frozen:
//!
//! 1. Call [`Summit::before_player`] and do what each [`Action`] says.
//! 2. Unless [`Summit::directs_player`] or [`Summit::skipping`], call
//!    `Player::update`, move the camera, call [`Summit::touch`], and only then
//!    apply the room's edges and the wind. Ask only after step 1: a launch hands
//!    the player back there, and they fly on in the same tick. The view's top is
//!    an edge, too, while there are [`Summit::camera_limits`].
//! 3. Call [`Summit::update`], and again do what each action says. An orb holds
//!    the player from where they are by now. Its throw comes from here as well,
//!    so the player first moves on the next tick.
//!
//! Two calls, because the original's ascents update before the player and
//! everything else here after. The level also asks:
//!
//! - [`Summit::skipping`]: while true, nothing else in the level moves.
//! - [`Summit::in_cutscene`]: the pause menu offers a skip, not a retry.
//! - [`Summit::time_rate`]: how fast everything runs, this story included.
//! - [`Summit::camera_limits`]: an orb holds the view, and with it the player.
//! - [`Summit::fade`]: how far the sky of a launch has covered the room.
//!
//! When the player leaves, go on drawing this through the transition, but
//! without its two calls. Once it is over call [`Summit::leave`], and drop this
//! only then.
//!
//! [`HeightDisplay`] outlives the room that asks for it, so the level keeps it.
//!
//! The B-Side has the same parts, and its last ascent talks too. The C-Side has
//! orbs and two conversations with Granny. Numbered flags and checkpoints are in [`crate::entities`]. The
//! dark ascent and the orbs of Farewell are in `farewell.rs`.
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
use crate::dialog::{
    self, Color, Host, Language, Layout, Metrics, Portrait, SaveField, Text, Textbox,
};
use crate::entities::{Effect, Object};
use crate::maps::{Point, Room};
use crate::player::{Event, Facing, MotionParticle, Player, State, Vec2};
use crate::prologue::{Portraits, Pose, Zoom};
use crate::runtime::calc::scene_interval;
use crate::runtime::{Routine, DELTA, Random, calc, ease};
use crate::save::Session;
use crate::settings::ScreenShake;
use crate::solids::{Actor, Axis, Rect, World};

/// Map entities that this module loads.
pub const HANDLED: [&str; 2] = ["SummitBackgroundManager", "badelineBoost"];

/// The event of the map trigger that starts the ending. Its place matters, so
/// this module reads the trigger itself.
const ENDING_EVENT: &str = "ch7_summit";
const WALK_SPEED: f32 = 64.0;
/// How many images a turn of the `spin` animation has.
const TURN: usize = 14;

/// Dialog keys of the ascents that talk.
const ASCENTS: [&str; 7] = [
    "CH7_Ascend_0",
    "CH7_Ascend_1",
    "CH7_Ascend_2",
    "CH7_Ascend_3",
    "CH7_Ascend_4",
    "CH7_Ascend_5",
    "CH7_BSIDE_ASCEND",
];

// ---------------------------------------------------------------------------
// What goes in and out
// ---------------------------------------------------------------------------

/// The chapter's words in the player's language, laid out once.
pub struct Texts {
    ascents: Vec<Text>,
    ending: Text,
    granny: [Text; 2],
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
        let parse = |key: &str| {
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
            Text::parse(language.get(key), layout)
        };
        Ok(Texts {
            ascents: ASCENTS
                .iter()
                .map(|key| parse(key))
                .collect::<dialog::Result<_>>()?,
            ending: parse("CH7_ENDING")?,
            granny: [parse("CH7_CSIDE_OLDLADY")?, parse("CH7_CSIDE_OLDLADY_B")?],
        })
    }
}

/// What the level knows at either half of a tick.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Input {
    /// Confirm or cancel went down this tick.
    pub confirm: bool,
    /// What the player's sprite plays. It goes on until a scene changes it.
    pub animation: &'static str,
    /// Top left of the view.
    pub camera: Point,
    /// Seconds that the level has run, counting this tick.
    pub clock: f32,
}

/// The original's particle types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Particle {
    /// `BadelineOldsite.P_Vanish`
    Vanish,
    /// `Player.P_Split`
    Split,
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
    PosePlayer(Pose),
    StartGranny,
    EndGranny,
    /// The manager owns the real player's position during the launch.
    StartAscent,
    PlacePlayer { at: Point, shake: bool },
    Face(Facing),
    Play(&'static str),
    SpinFrame(usize),
    /// The orb moves the player with collision and keeps their sprite running.
    BeginOrb,
    StopPlayer,
    PullPlayer(Point),
    LowerPlayer(f32),
    /// `Player::badeline_launch`
    BadelineLaunch {
        at_x: f32,
    },
    /// `Player::summit_launch`
    SummitLaunch {
        at_x: f32,
    },
    SetDashes(i32),
    /// Set how many dashes the player can have, in the session too.
    SetMaxDashes(i32),
    /// Put the view's top left corner here.
    MoveCamera(Point),
    /// Look this far, in pixels, past the player from now on.
    OffsetCamera(Point),
    /// Stop the music.
    StopMusic,
    /// Cut every sound in `bus:/gameplay_sfx`.
    StopGameplaySounds,
    /// The orb sets off, with `booster_relocate`. The sound goes along with
    /// the orb of this index in [`Cast::boosts`].
    StartBoostSound {
        boost: usize,
    },

    SetFlag(String, bool),
    AllowRetry(bool),
    LockPause(bool),
    /// The next move between rooms takes this long.
    SetTransitionSeconds(f32),
    /// Collect the berries that follow the player, stop the timer and store
    /// the chapter as complete. It goes on for now.
    RegisterCompletion,
    /// The screen is dark. Leave for the chapter's complete screen.
    LeaveChapter,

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
    /// Leave an afterimage of the orb of this index.
    BoostTrail {
        boost: usize,
    },
    /// Make a [`HeightDisplay`] with this index, in this room.
    ShowHeight(i32),
    /// Open the screen from white.
    OpenFromWhite(Opening),
}

/// How the screen opens after an ascent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opening {
    /// The original's `MountainWipe`.
    Mountain,
    /// As in the chapter with this number.
    Chapter(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cutscene {
    Granny,
    Ascent,
    Ending,
}

/// Badeline where a scene places her.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Badeline {
    pub position: Point,
    /// Draw her this far from her position, rounded down to a pixel.
    pub float: Point,
    pub animation: &'static str,
    /// The image to hold, if a scene picks it.
    pub frame: Option<usize>,
    pub facing: Facing,
    /// She swells for a moment when her mood changes.
    pub scale: f32,
}

/// Badeline's orb.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Boost {
    pub position: Point,
    /// How many of its stops it has left behind.
    pub node: usize,
    pub collidable: bool,
    pub travelling: bool,
    pub look: Option<BoostLook>,
}

/// Either gives off a white light at 0.7, which fades from 12 to 20, and a
/// bloom of 0.5 within 12.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BoostLook {
    /// Its sprite, which leans towards the player.
    Orb { lean: Point },
    /// `objects/badelineboost/stretch`, about its middle.
    Stretched { scale: (f32, f32), rotation: f32 },
}

/// The sky of a launch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ascent {
    pub index: i32,
    pub position: Point,
    /// Opacity of `75a0ab` over the view at depth 8900. It also goes for the
    /// streaks at depth 20 and the clouds at depth -1000000.
    pub fade: f32,
    /// Opacity of the white in front of everything, at depth -1000010.
    pub white: f32,
    /// The player has been thrown out at the top.
    pub launched: bool,
}

/// What to draw.
#[derive(Clone, Copy)]
pub struct Cast<'a> {
    pub(crate) granny: Option<&'a crate::ridge::Granny>,
    pub ascents: &'a [Ascent],
    pub boosts: &'a [Boost],
    /// More than one where an ascent follows the last orb in the same room.
    pub badelines: &'a [Badeline],
    pub textbox: Option<&'a Textbox>,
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

// The original runs on Mono, which works in doubles and rounds what it stores.
// The helpers below do the same, because it decides pixels.

fn approach(value: f32, target: f32, step: f32) -> f32 {
    let (from, step) = (f64::from(value), f64::from(step));
    if value > target {
        ((from - step) as f32).max(target)
    } else {
        ((from + step) as f32).min(target)
    }
}

/// `value` after a tick, for something that takes `seconds` from 0 to 1.
fn advance(value: f32, delta: f32, seconds: f32) -> f32 {
    (f64::from(value) + f64::from(delta) / f64::from(seconds)) as f32
}

fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    let (from, to) = (f64::from(from), f64::from(to));
    (from + (to - from) * f64::from(amount)) as f32
}

fn lerp_point(from: Point, to: Point, amount: f32) -> Point {
    point(lerp(from.x, to.x, amount), lerp(from.y, to.y, amount))
}

/// Moves `from` straight towards `to` by at most `step`.
fn approach_point(from: Point, to: Point, step: f32) -> Point {
    let way = point(to.x - from.x, to.y - from.y);
    let away = length(way);
    if step == 0.0 || away == 0.0 {
        return from;
    }
    if away < step {
        return to;
    }
    let scaled = |from: f32, way: f32| from + way / away * step;
    point(scaled(from.x, way.x), scaled(from.y, way.y))
}

fn point(x: f32, y: f32) -> Point {
    Point { x, y }
}

fn shifted(at: Point, x: f32, y: f32) -> Point {
    point(at.x + x, at.y + y)
}

fn length(way: Point) -> f32 {
    let (x, y) = (f64::from(way.x), f64::from(way.y));
    (x * x + y * y).sqrt() as f32
}

fn distance(from: Point, to: Point) -> f32 {
    length(point(to.x - from.x, to.y - from.y))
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

fn sin(angle: f32) -> f32 {
    f64::from(angle).sin() as f32
}

fn cos(angle: f32) -> f32 {
    f64::from(angle).cos() as f32
}

fn sine_in_out(t: f32) -> f32 {
    -cos(PI * t) / 2.0 + 0.5
}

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

/// The launch particles and their shared random stream belong to the level.
/// Room loading has its own random state. A transition keeps this stream.
#[derive(Clone)]
pub struct Sky {
    /// Farewell's last scene also draws its particles from this stream.
    pub(crate) random: Random,
    pub(crate) glitch_seed: f32,
    dust_ease: f32,
    /// Whether the noise that frays the edges of dust is made.
    has_noise: bool,
    clock: f32,
    pub(crate) delta: f32,
    launch_left: f32,
    shake_left: f32,
    refill_breaks: Vec<Option<f32>>,
    absorb_delays: Vec<f32>,
    /// How many tiles of broken move blocks were ever made. They are used again.
    pub(crate) made_pieces: u32,
    /// How many particles of glow or disappearance, and of travel the boosters leave in this
    /// tick, once it is their turn.
    boost_trail: Option<(u32, u32)>,
    pub streaks: Vec<SkyParticle>,
    pub clouds: Vec<SkyParticle>,
}

#[derive(Clone)]
pub struct SkyParticle {
    pub at: Point,
    speed: f32,
    pub scale: (f32, f32),
    pub image: usize,
    pub color: [u8; 4],
}

impl Default for Sky {
    fn default() -> Self {
        Self {
            random: Random::new(1),
            glitch_seed: 0.0,
            dust_ease: 0.0,
            has_noise: false,
            clock: 0.0,
            delta: DELTA,
            launch_left: 0.0,
            shake_left: 0.0,
            refill_breaks: Vec::new(),
            absorb_delays: Vec::new(),
            made_pieces: 0,
            boost_trail: None,
            streaks: Vec::new(),
            clouds: Vec::new(),
        }
    }
}

impl Sky {
    // Monocle.ParticleSystem samples X and Y, then ParticleType always
    // samples direction, speed, life and spin. The renderer has its own RNG.
    const BASIC: u32 = 6;
    const DUST: u32 = Self::BASIC + 3; // texture, size, rotation
    const SHARD: u32 = Self::BASIC + 2; // rotation plus spin sign or size

    pub(crate) fn consume(&mut self, draws: u32) {
        for _ in 0..draws {
            self.random.next();
        }
    }

    /// For `count` plain particles, whose place takes numbers only if they spread.
    pub(crate) fn emit_plain(&mut self, count: u32, spreads: bool) {
        self.consume(count * if spreads { Self::BASIC } else { Self::BASIC - 2 });
    }

    fn interval(&self, seconds: f32) -> bool {
        scene_interval(self.clock, self.delta, seconds)
    }

    pub(crate) fn begin_tick(&mut self, clock: f32, delta: f32, transitioning: bool) {
        self.clock = clock;
        self.delta = delta;
        if transitioning {
            // Level and DustEdges still run while the room's entities wait.
            self.glitch_seed = self.random.next_f32();
            self.update_noise(delta);
        } else {
            // Only orbs present at the start of this scene turn can update.
            for delay in &mut self.absorb_delays {
                *delay -= DELTA;
            }
            self.before_player(delta);
        }
    }

    pub(crate) fn before_refills(&mut self, objects: &[Object]) {
        for object in objects {
            if let Object::Refill(refill) = object
                && refill.respawn_timer > 0.0
                && refill.respawn_timer <= DELTA
            {
                self.consume(16 * Self::BASIC);
            }
        }
        // RefillRoutine shakes on its first turn after the freeze, waits
        // 0.05 seconds, then resumes on the following turn to emit shards.
        let before = self.refill_breaks.len();
        self.refill_breaks.retain_mut(|wait| match wait {
            None => {
                self.shake_left = 0.3;
                *wait = Some(0.05);
                true
            }
            Some(left) if *left > 0.0 => {
                *left -= self.delta;
                true
            }
            Some(_) => false,
        });
        let broken = before - self.refill_breaks.len();
        self.consume(broken as u32 * 10 * Self::SHARD);
    }

    /// Refill.Update runs on scene time even when the player has no turn.
    /// Spent refills already had their turn before the player, including
    /// any that just respawned. Newly collected ones are no longer available.
    /// Returns what the glow takes once it is the refills' turn.
    pub(crate) fn refill_glow(&self, objects: &[Object]) -> u32 {
        if !self.interval(0.1) {
            return 0;
        }
        let glows = |object: &&Object| matches!(object, Object::Refill(refill) if refill.can_glow());
        objects.iter().filter(glows).count() as u32 * Self::BASIC
    }

    pub(crate) fn refill_effects(&mut self, effects: &[Effect]) {
        // Only a spent crystal freezes the level in Entities::update.
        for effect in effects {
            if matches!(effect, Effect::Freeze(_)) {
                self.refill_breaks.push(None);
            }
        }
    }

    pub(crate) fn leave_room(&mut self) {
        self.streaks.clear();
        self.clouds.clear();
        self.refill_breaks.clear();
        self.absorb_delays.clear();
        self.boost_trail = None;
    }

    pub(crate) fn launch(&mut self) {
        self.launch_left = 0.4;
    }

    pub(crate) fn player_turn(&mut self, player: &Player, events: &[Event]) {
        for event in events {
            match event {
                Event::Jumped(_) => self.consume(4 * Self::DUST),
                Event::Landed(speed) if *speed >= 80.0 => self.consume(8 * Self::DUST),
                _ => {}
            }
        }
        match player.motion_particle {
            Some(MotionParticle::Slide) if self.interval(0.01) => self.consume(Self::DUST),
            Some(MotionParticle::Dash) if self.interval(0.02) => self.consume(Self::BASIC),
            Some(MotionParticle::RedDash) => self.consume(8 * Self::DUST),
            Some(MotionParticle::SummitLand) => {
                self.consume((12 + 8 + 8) * Self::DUST + 30 * Self::BASIC);
            }
            Some(MotionParticle::SummitLaunch) => {
                self.launch_left -= self.delta;
                if self.launch_left > 0.0 && self.interval(0.03) {
                    self.consume(Self::SHARD);
                }
            }
            _ => {}
        }
        // UpdateSprite skips the entire skid branch when a scene takes control.
        if player.in_control()
            && player.is_dash_attacking()
            && player.on_ground()
            && player.dash_direction().y == 0.0
            && !player.is_ducking()
            && player.speed.x != 0.0
            && player.move_x == -sign(player.speed.x)
            && self.interval(0.02)
        {
            self.consume(Self::DUST);
        }
    }

    /// The manager places the player before DustEdges. Textbox and the
    /// booster sprite update after that, before the booster's travel tween.
    pub(crate) fn after_scene(&mut self, story: &Summit, actions: &[Action]) {
        self.finish_boosters(story);
        if story.stage.get().speech.is_some() && self.interval(0.05) {
            self.consume(1);
        }
        let (mut glow, mut travel) = (0, 0);
        for action in actions {
            match *action {
                Action::Effect(Effect::Shake {
                    direction: (0.0, 0.0),
                    seconds,
                }) => {
                    self.shake_left = seconds;
                }
                Action::Particles { kind, count, .. } => match kind {
                    Particle::Split => self.consume(count * (Self::BASIC + 1)),
                    Particle::Vanish | Particle::BoostGlow => glow += count,
                    Particle::BoostMove => travel += count,
                },
                _ => {}
            }
        }
        self.boost_trail = Some((glow, travel));
    }

    // BadelineBoost updates at depth -1000000. Its weighted sprite chooser
    // must see the draws from the room's refills, platforms and dream blocks.
    pub(crate) fn finish_boosters(&mut self, story: &Summit) {
        let Some((glow, travel)) = self.boost_trail.take() else {
            return;
        };
        self.consume(glow * Self::BASIC);
        for orb in &mut story.stage.get().orbs {
            orb.sprite.update(self.delta, &mut self.random);
        }
        self.consume(travel * Self::SHARD);

        // AbsorbOrb runs after the booster. Its curve and duration are
        // sampled only when its initial burst ends, even in slow motion.
        let before = self.absorb_delays.len();
        self.absorb_delays.retain(|delay| *delay > 0.0);
        self.consume((before - self.absorb_delays.len()) as u32 * 2);
    }

    /// A move block broke. `loose` tiles lie about now, `pieces` of them its own.
    pub(crate) fn break_block(&mut self, loose: u32, pieces: u32) {
        let new = loose.saturating_sub(self.made_pieces);
        self.made_pieces += new;
        // A new one picks its image and which way that faces, and each its
        // speed, angle, spin and the sign of that.
        self.consume(new * 2 + pieces * 4);
    }

    pub(crate) fn push_dust(&mut self) {
        // BurstFG still samples both coordinates with a zero spread.
        self.consume(Self::DUST);
    }

    pub(crate) fn shake_for(&mut self, seconds: f32) {
        self.shake_left = self.shake_left.max(seconds);
    }

    pub(crate) fn zip_arrived(&mut self) {
        // ZipMover.Sequence only calls Level.Shake on the outbound arrival.
        self.shake_for(0.3);
    }

    pub(crate) fn gem(&mut self) {
        self.shake_left = 0.3;
        self.consume(10 * Self::SHARD);
        for _ in 0..10 {
            let delay = 0.7 + self.random.next_f32() * 0.3;
            self.absorb_delays.push(delay);
            self.consume(2); // burst speed and direction
        }
    }

    pub(crate) fn finish_tick(&mut self, raw: f32, directed: bool, setting: ScreenShake) {
        if directed || setting == ScreenShake::Off {
            self.shake_left = 0.0;
        } else if self.shake_left > 0.0 {
            if scene_interval(raw, DELTA, 0.04) {
                self.consume(2);
            }
            let speed = if setting == ScreenShake::Half {
                1.5
            } else {
                1.0
            };
            self.shake_left -= DELTA * speed;
        }
    }

    /// Farewell's final launch adds just the streaks, with no clouds.
    pub(crate) fn begin_streaks(&mut self, slices: usize) {
        let random = &mut self.random;
        self.streaks = (0..80)
            .map(|_| {
                let x = 160.0 + random.range_f32(24.0, 144.0) * random.facing() as f32;
                let at = point(x, random.next_f32() * 436.0);
                let factor = calc::clamped_map((x - 160.0).abs(), 0.0, 160.0, 0.25, 1.0);
                let speed = factor * random.range_f32(600.0, 2000.0);
                let stretch = |end| calc::clamped_map(speed, 600.0, 2000.0, 1.0, end);
                let size = stretch(4.0);
                SkyParticle {
                    at,
                    speed,
                    scale: (stretch(0.25) * size, stretch(2.0) * size),
                    image: random.below(slices),
                    color: [[255; 4], [0xe6, 0x9e, 0xcb, 255]][random.below(2)],
                }
            })
            .collect();
    }

    pub fn begin(&mut self, slices: usize, clouds: usize) {
        self.begin_streaks(slices);
        let random = &mut self.random;
        // Clouds.Alpha starts at zero. Even transparent clouds share the
        // generator used by the player's shake on the way down.
        self.clouds = (0..10)
            .map(|_| SkyParticle {
                at: point(random.next_f32() * 320.0, random.next_f32() * 900.0),
                speed: (400 + random.below(400)) as f32,
                scale: (1.0, 1.0),
                image: random.below(clouds),
                color: [0xb6, 0x4a, 0x86, 0],
            })
            .collect();
    }

    pub fn before_player(&mut self, delta: f32) {
        // Level.Update samples the shader seed even when the screen is clear.
        self.glitch_seed = self.random.next_f32();
        for particle in &mut self.streaks {
            particle.at.y += particle.speed * delta;
        }
    }

    pub fn shake(&mut self, at: Point) -> Point {
        let (x, y) = self.random.shake_vector();
        shifted(at, x, y)
    }

    fn update_noise(&mut self, delta: f32) {
        // DustEdges chooses the next noise offset after a complete blend.
        self.dust_ease = approach(self.dust_ease, 1.0, delta);
        if self.dust_ease == 1.0 {
            let _noise_to = point(self.random.next_f32(), self.random.next_f32());
            self.dust_ease = 0.0;
        }
    }

    /// Ends a tick. The first picture of a room with dust makes two images of
    /// noise, 128 by 72, which later rooms use again.
    pub(crate) fn show_dust(&mut self, has_dust: bool) {
        if has_dust && !std::mem::replace(&mut self.has_noise, true) {
            self.consume(2 * 128 * 72);
        }
    }

    pub fn after_player(&mut self, delta: f32) {
        self.update_noise(delta);
        for particle in &mut self.clouds {
            particle.at.y += particle.speed * delta;
        }
    }
}

// ---------------------------------------------------------------------------
// The player
// ---------------------------------------------------------------------------

/// What the scenes see of the player.
#[derive(Clone, Copy)]
struct Body {
    position: Point,
    hitbox: Rect,
    hurtbox: Rect,
    facing: Facing,
    speed: Vec2,
    /// The part of a pixel not moved yet.
    remainder: [f32; 2],
    animation: &'static str,
    dashes: i32,
    max_dashes: i32,
    dead: bool,
}

impl Body {
    fn look(player: &Player, animation: &'static str) -> Body {
        let at = player.place();
        let remainder = player.remainder();
        let rect = |it: crate::player::Rect| Rect::new(it.x, it.y, it.width, it.height);
        Body {
            position: point(at.x, at.y),
            hitbox: rect(player.hitbox()),
            hurtbox: rect(player.hurtbox()),
            facing: player.facing,
            speed: player.speed,
            remainder: [remainder.x, remainder.y],
            animation,
            dashes: player.dashes,
            max_dashes: player.inventory.dashes,
            dead: player.state() == State::Dead,
        }
    }

    fn center(&self) -> Point {
        let middle = self.hitbox.height as f32 / 2.0;
        shifted(self.position, 0.0, -middle)
    }
}

/// The player while a scene moves them.
#[derive(Clone)]
struct Puppet {
    actor: Actor,
    speed: Vec2,
    facing: Facing,
    animation: &'static str,
    /// Walking somewhere, which turns friction off.
    walks: bool,
    /// Picks animations by itself.
    animates: bool,
}

impl Puppet {
    fn new(body: &Body) -> Puppet {
        // The original stands a ducking player up.
        let mut actor = Actor::new(standing(body.position));
        actor.remainder = body.remainder;
        Puppet {
            actor,
            speed: body.speed,
            facing: body.facing,
            animation: body.animation,
            walks: false,
            animates: true,
        }
    }

    fn position(&self) -> Point {
        let rect = self.actor.rect;
        point((rect.x + 4) as f32, rect.bottom() as f32)
    }

    fn pose(&self) -> Pose {
        let rect = self.actor.rect;
        Pose {
            position: (rect.x + 4, rect.bottom()),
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

    /// The player's own update while they are nobody's to steer.
    fn update(&mut self, world: &World, delta: f32) {
        let on_ground = world.ground_below(self.actor.rect, 1, true).is_some();
        if !on_ground {
            self.speed.y = approach(self.speed.y, 160.0, 900.0 * delta);
        }
        if !self.walks {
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
        if self.speed == Vec2::ZERO {
            return;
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

/// Whether an orb's circle and the player overlap.
fn touches(orb: Point, rect: Rect) -> bool {
    let nearest = point(
        orb.x.clamp(rect.x as f32, rect.right() as f32),
        orb.y.clamp(rect.y as f32, rect.bottom() as f32),
    );
    distance(orb, nearest) < 16.0
}

// ---------------------------------------------------------------------------
// The cast
// ---------------------------------------------------------------------------

type Id = u32;

/// The original's `BadelineDummy`.
#[derive(Clone)]
struct Double {
    id: Id,
    view: Badeline,
    float_speed: f32,
    floatness: f32,
    /// Which way she sways.
    float_way: Point,
    sway: f32,
    /// What to go back to when the textbox shows no strong mood.
    mood_over: Option<&'static str>,
    /// How much of the swelling is left, and where its wave is.
    swell: (f32, f32),
}

impl Double {
    /// Follows the mood that the textbox shows, and sways, four seconds a turn.
    fn update(&mut self, mood: Option<&'static str>, delta: f32) {
        // While she circles the player, she keeps to that.
        let mood = mood.filter(|_| self.view.frame.is_none());
        if let Some(mood) = mood {
            if self.mood_over.is_none() {
                self.mood_over = Some(self.view.animation);
                if mood == "angry" {
                    self.swell = (1.0, 0.0);
                }
            }
            self.view.animation = mood;
        } else if let Some(before) = self.mood_over.take() {
            if self.view.animation == "angry" {
                self.swell = (1.0, 0.0);
            }
            // Her throw does not loop, so by now nothing of it is left to play.
            let is_over = before == "boost";
            self.view.animation = if is_over { "fallSlow" } else { before };
        }
        let (left, angle) = &mut self.swell;
        if *left > 0.0 {
            *angle += TAU * 4.0 * delta;
            *left = (*left - delta / 0.5).max(0.0);
            self.view.scale = 1.0 + 0.25 * cos(*angle) * *left;
        }
        let step = f64::from(TAU) * 0.25 * f64::from(delta);
        self.sway = (f64::from(self.sway) + step) as f32;
        let reach = sin(self.sway) * self.floatness;
        self.view.float = point(self.float_way.x * reach, self.float_way.y * reach);
    }
}

/// What Badeline's sprite does while she says this, if she is worked up.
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
    let angry = angry.iter().any(|name| is(&speaker.animation, name));
    angry.then_some("angry")
}

/// Sprites.xml, badelineBoost. Sprite.Update keeps running even while
/// hidden. Flash and blink return to idle without another random choice.
#[derive(Clone, Default)]
struct BoostSprite {
    elapsed: f32,
    frame: u8,
    extra: u8,
}

impl BoostSprite {
    fn update(&mut self, delta: f32, random: &mut Random) {
        self.elapsed += delta;
        if self.elapsed < 0.08 {
            return;
        }
        self.elapsed -= 0.08;
        if self.extra > 0 {
            self.extra -= 1;
            return;
        }
        self.frame += 1;
        if self.frame == 6 {
            self.frame = 0;
            self.extra = match random.below(10 + 2 + 1) {
                0..10 => 0,
                10..12 => 6,
                _ => 14,
            };
        }
    }
}

#[derive(Clone)]
struct Orb {
    sprite: BoostSprite,
    nodes: Vec<Point>,
    view: Boost,
    locks_camera: bool,
    /// Holds the player still.
    holds: bool,
    gone: bool,
}

#[derive(Clone)]
struct Manager {
    view: Ascent,
    is_intro: bool,
    /// Which of the ascents' texts it says.
    line: Option<usize>,
}

/// Black over the screen.
#[derive(Clone, Copy)]
struct Wipe {
    percent: f32,
    seconds: f32,
    /// Seconds that it stays once it is through.
    lingers: f32,
    /// To the dark, not from it.
    closes: bool,
    /// It first moves on the tick after it starts.
    is_new: bool,
    /// It waits a tick once it is through, then goes.
    is_through: bool,
    /// Then the chapter is over.
    leaves: bool,
}

impl Wipe {
    fn new(seconds: f32, closes: bool) -> Wipe {
        Wipe {
            percent: 0.0,
            seconds,
            lingers: 0.0,
            closes,
            is_new: true,
            is_through: false,
            leaves: false,
        }
    }

    fn opacity(&self) -> f32 {
        if self.closes {
            cube_out(self.percent)
        } else {
            1.0 - cube_in(self.percent)
        }
    }

    /// Screen fades ignore the time rate. Returns true once it is to go.
    fn update(&mut self) -> bool {
        if std::mem::take(&mut self.is_new) {
            return false;
        }
        if self.is_through {
            return true;
        }
        if self.percent < 1.0 {
            self.percent = approach(self.percent, 1.0, DELTA / self.seconds);
        } else if self.lingers > 0.0 {
            self.lingers -= DELTA;
        } else {
            self.is_through = true;
        }
        false
    }
}

/// What a page of the ending's dialog waits for.
type Cue = usize;

#[derive(Clone)]
struct Speech {
    textbox: Textbox,
    cues: usize,
    cue: Option<Script>,
}

/// Whose scripts to run. They run in the order in which the original updates
/// their entities.
#[derive(Clone, Copy)]
enum Owner {
    /// Before the player.
    Managers,
    Scene,
    Boosts,
}

#[derive(Clone)]
struct Stage {
    texts: Rc<Texts>,
    input: Input,
    delta: f32,
    bounds: Rect,
    /// The level's solids. It lends them for each call.
    world: World,
    /// The player as the level last showed them.
    look: Body,
    puppet: Option<Puppet>,
    /// Which orb the player has met in this tick's step. `None` until
    /// [`Summit::touch`] has asked.
    met: Option<Option<usize>>,
    managers: Vec<Manager>,
    orbs: Vec<Orb>,
    doubles: Vec<Double>,
    /// Who joins, and who goes, at the start of the next tick.
    new_doubles: Vec<Double>,
    old_doubles: Vec<Id>,
    next_double: Id,
    speech: Option<Speech>,
    new_speech: Option<Speech>,
    /// The scripts of managers, of the scene, and of the orbs.
    scripts: [Vec<Script>; 3],
    /// Joins at the start of the next tick.
    new_scene: Option<Scene>,
    scene: Option<Scene>,
    in_cutscene: bool,
    /// Where the player is once the scene ends.
    origin: Option<Point>,
    ending: Option<Rect>,
    granny: Option<crate::ridge::Granny>,
    conversation: usize,
    hover: f32,
    cooldown: f32,
    zoom: Zoom,
    wipe: Option<Wipe>,
    /// The chapter is over, and the screen stays dark.
    has_left: bool,
    time_rate: f32,
    /// How low the orbs let the view go, once it was higher.
    camera_floor: f32,
    is_locked: bool,
    actions: Vec<Action>,
}

#[derive(Clone, Copy, PartialEq)]
enum Scene {
    Granny { at: Point },
    Ascent { index: i32, line: usize },
    Ending { target: Point },
}

impl Stage {
    fn body(&self) -> Body {
        let Some(puppet) = &self.puppet else {
            return self.look;
        };
        Body {
            position: puppet.position(),
            hitbox: puppet.actor.rect,
            facing: puppet.facing,
            speed: puppet.speed,
            remainder: puppet.actor.remainder,
            animation: puppet.animation,
            ..self.look
        }
    }

    fn look_at(&mut self, player: &Player) {
        self.look = Body::look(player, self.input.animation);
        if self.look.dead {
            self.puppet = None;
        }
    }

    /// The orb that a player who is free to move meets where they are.
    fn orb_met_by(&self, look: &Body) -> Option<usize> {
        if self.puppet.is_some() || look.dead {
            return None;
        }
        let mut orbs = self.orbs.iter();
        orbs.position(|orb| orb.view.collidable && touches(orb.view.position, look.hurtbox))
    }

    fn move_camera(&mut self, to: Point) {
        self.input.camera = to;
        self.actions.push(Action::MoveCamera(to));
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

    fn sound(&self, event: &'static str, position: Point) {
        self.act(Action::Effect(Effect::Sound {
            event,
            position,
            parameters: Vec::new(),
        }));
    }

    fn shake(&self, direction: (f32, f32), seconds: f32) {
        self.act(Action::Effect(Effect::Shake { direction, seconds }));
    }

    fn burst(&self, at: Point, seconds: f32, radius: (f32, f32), strength: f32) {
        self.act(Action::Burst {
            at,
            seconds,
            radius,
            strength,
        });
    }

    fn emit(&self, kind: Particle, count: u32, at: Point, spread: f32) {
        self.act(Action::Particles {
            kind,
            count,
            at,
            spread: point(spread, spread),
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
            progress = advance(progress, self.delta(), seconds);
        }
    }

    /// Runs beside the script that starts it, from the next tick on.
    fn spawn(&self, owner: Owner, script: impl Future<Output = ()> + 'static) {
        self.get().scripts[owner as usize].push(Box::pin(script));
    }

    fn run_scripts(&self, owner: Owner) {
        let mut scripts = std::mem::take(&mut self.get().scripts[owner as usize]);
        scripts.retain_mut(|script| !resume(script));
        // Those that joined meanwhile come last.
        let joined = &mut self.get().scripts[owner as usize];
        scripts.append(joined);
        *joined = scripts;
    }

    // The player

    fn body(&self) -> Body {
        self.get().body()
    }

    fn feet(&self) -> Point {
        self.body().position
    }

    /// Runs `change` on the puppet, taking over the player if need be. The
    /// original's scripts go on after a death too, with nobody to move.
    fn puppet(&self, change: impl FnOnce(&mut Puppet, &World)) {
        let stage = &mut *self.get();
        if !stage.look.dead {
            let puppet = stage.puppet.get_or_insert_with(|| Puppet::new(&stage.look));
            change(puppet, &stage.world);
        }
    }

    fn set_dashes(&self, dashes: i32) {
        let stage = &mut *self.get();
        stage.look.dashes = dashes;
        stage.actions.push(Action::SetDashes(dashes));
    }

    /// Walks to within four pixels of `x`, or to a wall.
    async fn walk_to(&self, x: f32, pace: f32) {
        self.puppet(|_, _| ());
        let offset = || x - self.feet().x;
        if offset().abs() <= 4.0 {
            return;
        }
        let side = sign(offset());
        self.puppet(|puppet, _| {
            puppet.walks = true;
            puppet.facing = facing(side);
        });
        let meets_wall = || {
            let stage = self.get();
            let beside = stage.body().hitbox.offset(side, 0);
            stage.world.solid_at(beside).is_some()
        };
        while offset().abs() > 4.0 && !meets_wall() {
            let (target, delta) = (sign(offset()) as f32 * WALK_SPEED * pace, self.delta());
            self.puppet(|puppet, _| {
                puppet.speed.x = approach(puppet.speed.x, target, 1000.0 * delta);
            });
            frame().await;
        }
        self.puppet(|puppet, _| {
            puppet.walks = false;
            puppet.animation = "idle";
        });
    }

    // Badeline

    /// She joins at the start of the next tick.
    fn add_double(&self, position: Point, facing: Facing) -> Id {
        let stage = &mut *self.get();
        let id = stage.next_double;
        stage.next_double += 1;
        stage.new_doubles.push(Double {
            id,
            view: Badeline {
                position,
                float: Point::default(),
                animation: "fallSlow",
                frame: None,
                facing,
                scale: 1.0,
            },
            float_speed: 120.0,
            floatness: 2.0,
            float_way: point(0.0, 1.0),
            sway: 0.0,
            mood_over: None,
            swell: (0.0, 0.0),
        });
        id
    }

    fn remove_double(&self, id: Id) {
        self.get().old_doubles.push(id);
    }

    fn double(&self, id: Id, change: impl FnOnce(&mut Double)) {
        let stage = &mut *self.get();
        let mut doubles = stage.doubles.iter_mut().chain(&mut stage.new_doubles);
        if let Some(double) = doubles.find(|double| double.id == id) {
            change(double);
        }
    }

    fn double_at(&self, id: Id) -> Point {
        let mut at = Point::default();
        self.double(id, |her| at = her.view.position);
        at
    }

    async fn float_to(&self, id: Id, target: Point, faces: bool) {
        let from = self.double_at(id);
        self.double(id, |her| {
            her.view.animation = "fallSlow";
            if faces && target.x != from.x {
                her.view.facing = facing(sign(target.x - from.x));
            }
        });
        let away = distance(from, target).max(f32::MIN_POSITIVE);
        let across = point(-(target.y - from.y) / away, (target.x - from.x) / away);
        let mut speed = 0.0;
        while self.double_at(id) != target {
            let delta = self.delta();
            self.double(id, |her| {
                speed = approach(speed, her.float_speed, 240.0 * delta);
                her.view.position = approach_point(her.view.position, target, speed * delta);
                her.floatness = approach(her.floatness, 4.0, 8.0 * delta);
                her.float_way = approach_point(her.float_way, across, delta * 12.0);
            });
            frame().await;
        }
        loop {
            let delta = self.delta();
            let mut settled = true;
            self.double(id, |her| {
                settled = her.floatness == 2.0;
                her.floatness = approach(her.floatness, 2.0, 8.0 * delta);
            });
            if settled {
                break;
            }
            frame().await;
        }
    }

    // The screen

    async fn camera_to(&self, target: Point, seconds: f32) {
        let from = self.get().input.camera;
        let step = |progress| {
            let at = lerp_point(from, target, cube_in_out(progress));
            self.get().move_camera(at);
        };
        self.over(seconds, step).await;
        self.get().move_camera(target);
    }

    async fn zoom_to(&self, focus: Point, factor: f32, seconds: f32) {
        self.get().zoom.focus = focus;
        let step = |progress| self.get().zoom.factor = lerp(1.0, factor, sine_in_out(progress));
        self.over(seconds, step).await;
        self.get().zoom.factor = factor;
    }

    async fn wiped(&self) {
        while self.get().wipe.is_some_and(|wipe| wipe.percent < 1.0) {
            frame().await;
        }
    }

    async fn say(&self, text: Text, cues: usize) {
        nested(async {
            self.get().new_speech = Some(Speech {
                textbox: Textbox::new(text),
                cues,
                cue: None,
            });
            let talks = || {
                let stage = self.get();
                let speech = stage.new_speech.as_ref().or(stage.speech.as_ref());
                speech.is_some_and(|speech| speech.textbox.is_open())
            };
            while talks() {
                frame().await;
            }
        })
        .await;
    }

    // Scenes

    /// Lets everyone join and leave that the last tick asked to.
    fn settle(&self) {
        let new_scene = {
            let stage = &mut *self.get();
            let old = std::mem::take(&mut stage.old_doubles);
            stage.doubles.append(&mut stage.new_doubles);
            stage.doubles.retain(|double| !old.contains(&double.id));
            stage.orbs.retain(|orb| !orb.gone);
            if let Some(speech) = stage.new_speech.take() {
                stage.speech = Some(speech);
            } else if stage
                .speech
                .as_ref()
                .is_some_and(|speech| !speech.textbox.is_open())
            {
                stage.speech = None;
            }
            stage.new_scene.take()
        };
        let Some(scene) = new_scene else {
            return;
        };
        self.get().scene = Some(scene);
        self.get().in_cutscene = true;
        match scene {
            Scene::Granny { at } => {
                self.puppet(|_, _| ());
                self.act(Action::StartGranny);
                self.spawn(Owner::Scene, talk_to_granny(self.clone(), at));
            }
            Scene::Ascent { line, .. } => {
                self.spawn(Owner::Scene, circle_each_other(self.clone(), line));
            }
            Scene::Ending { target } => {
                self.act(Action::RegisterCompletion);
                self.spawn(Owner::Scene, talk_at_the_top(self.clone(), target));
            }
        }
    }

    fn leave_chapter(&self) {
        self.get().has_left = true;
        self.act(Action::LeaveChapter);
    }

    /// Ends the running scene, whether it ran out or the player skipped it.
    fn end_scene(&self, skipped: bool) {
        let Some(scene) = self.get().scene.take() else {
            return;
        };
        match scene {
            Scene::Granny { .. } => {
                let mut stage = self.get();
                stage.puppet = None;
                stage.conversation += 1;
                stage.granny.as_mut().unwrap().set_laughing(false);
                stage.actions.push(Action::EndGranny);
            }
            Scene::Ascent { index, .. } => {
                let ids: Vec<Id> = {
                    let stage = self.get();
                    let all = stage.doubles.iter().chain(&stage.new_doubles);
                    all.filter(|her| her.view.animation == "spin")
                        .map(|her| her.id)
                        .collect()
                };
                self.get().old_doubles.extend(ids);
                // A scene skipped before its first tick has not met the player.
                let origin = self.get().origin.take();
                if let Some(at) = origin {
                    self.set_dashes(2);
                    self.act(Action::PlacePlayer { at, shake: false });
                }
                self.act(Action::ShowHeight(index));
            }
            Scene::Ending { .. } => {
                self.act(Action::StopMusic);
                self.act(Action::LockPause(true));
                if skipped {
                    self.act(Action::StopGameplaySounds);
                    self.leave_chapter();
                } else {
                    self.get().wipe = Some(Wipe {
                        lingers: 1.0,
                        leaves: true,
                        ..Wipe::new(2.0, true)
                    });
                }
            }
        }
        if !skipped {
            // A skip only ends once the screen is open again.
            self.get().in_cutscene = false;
        }
    }
}

/// Skips the running scene behind a dark screen.
async fn skip(stage: Shared) {
    // The ending leads out of the chapter, so the screen stays dark.
    let opens = !matches!(stage.get().scene, Some(Scene::Ending { .. }));
    stage.get().wipe = Some(Wipe::new(0.25, true));
    nested(stage.wiped()).await;
    stage.get().scripts[Owner::Scene as usize].clear();
    stage.end_scene(true);
    stage.get().zoom = Zoom::default();
    if opens {
        // This one moves at once.
        stage.get().wipe = Some(Wipe {
            is_new: false,
            ..Wipe::new(0.25, false)
        });
        nested(stage.wiped()).await;
    }
}

// ---------------------------------------------------------------------------
// The ascents
// ---------------------------------------------------------------------------

/// Lifts the player off once they are as high as the manager, and out at the
/// top after the scene.
async fn ascend(stage: Shared, which: usize) {
    let (line, index, is_intro, text) = {
        let manager = &stage.get().managers[which];
        let view = manager.view;
        (view.position.y, view.index, manager.is_intro, manager.line)
    };
    let view = |change: &dyn Fn(&mut Ascent)| change(&mut stage.get().managers[which].view);
    while stage.body().dead || stage.feet().y > line {
        frame().await;
    }
    stage.act(Action::SetFlag(format!("beginswap_{index}"), true));
    stage.act(Action::StartAscent);
    if is_intro {
        view(&|ascent| ascent.fade = 1.0);
        let middle = stage.body().center();
        stage.get().move_camera(shifted(middle, -160.0, -90.0));
        stage.wait(2.3).await;
    } else {
        nested(async {
            loop {
                let step = stage.delta() / 0.8;
                let fade = approach(stage.get().managers[which].view.fade, 1.0, step);
                view(&|ascent| ascent.fade = fade);
                if fade == 1.0 {
                    break;
                }
                frame().await;
            }
        })
        .await;
        if let Some(line) = text {
            stage.wait(0.25).await;
            stage.get().new_scene = Some(Scene::Ascent { index, line });
            frame().await;
            while stage.get().scene.is_some() {
                frame().await;
            }
        } else {
            stage.wait(0.5).await;
        }
    }
    stage.act(Action::AllowRetry(false));
    stage.act(Action::Play("launch"));
    stage.sound("event:/char/madeline/summit_flytonext", stage.feet());
    stage.wait(0.25).await;
    let from = stage.feet();
    stage
        .over(1.0, |progress| {
            let at = lerp_point(from, shifted(from, 0.0, 60.0), ease::cube_in_out(progress));
            stage.act(Action::PlacePlayer { at, shake: true });
        })
        .await;
    let from = stage.feet();
    stage
        .over(0.5, |progress| {
            let before = stage.feet().y;
            let at = lerp_point(from, shifted(from, 0.0, -160.0), ease::sine_in(progress));
            stage.act(Action::PlacePlayer { at, shake: false });
            if progress == 0.0 || calc::on_interval(at.y, before, 16.0) {
                let mut player = stage.body();
                player.position = at;
                stage.act(Action::SpeedRing(player.center()));
            }
            view(&|ascent| ascent.white = (progress - 0.5).max(0.0) * 2.0);
        })
        .await;
    stage.act(Action::AllowRetry(true));
    view(&|ascent| ascent.launched = true);
    let (at_x, top) = (stage.feet().x, stage.get().bounds.y as f32);
    stage.act(Action::PlacePlayer { at: point(at_x, top), shake: false });
    stage.act(Action::SummitLaunch { at_x });
    stage.act(Action::SetFlag(format!("bgswap_{index}"), true));
    stage.act(Action::SetTransitionSeconds(0.05));
    if is_intro {
        stage.act(Action::ShowHeight(index));
    }
}

/// The player and Badeline circle each other as they talk.
async fn circle_each_other(stage: Shared, line: usize) {
    let origin = stage.feet();
    stage.get().origin = Some(origin);
    let part = |stage: &Shared| {
        stage.emit(Particle::Split, 16, stage.body().center(), 6.0);
        stage.burst(stage.feet(), 0.4, (8.0, 32.0), 0.5);
    };
    stage.sound("event:/char/badeline/maddy_split", Point::default());
    part(&stage);
    stage.set_dashes(1);
    stage.act(Action::Face(Facing::Right));
    let her = stage.add_double(origin, Facing::Left);
    let spins = Rc::new(Cell::new(true));
    stage.spawn(Owner::Scene, spin(stage.clone(), her, spins.clone()));
    let text = stage.get().texts.ascents[line].clone();
    stage.say(text, 0).await;
    stage.sound("event:/char/badeline/maddy_join", Point::default());
    spins.set(false);
    stage.wait(0.25).await;
    stage.remove_double(her);
    stage.set_dashes(2);
    part(&stage);
    stage.end_scene(false);
}

async fn spin(stage: Shared, her: Id, spins: Rc<Cell<bool>>) {
    let center = stage.feet();
    let (mut reach, mut angle) = (0.0, PI / 2.0);
    stage.act(Action::Play("spin"));
    stage.double(her, |her| {
        her.view.animation = "spin";
        her.view.facing = Facing::Right;
    });
    while spins.get() || reach > 0.0 {
        let delta = stage.delta();
        reach = approach(reach, if spins.get() { 1.0 } else { 0.0 }, delta * 4.0);
        let image = (angle / TAU * TURN as f32 + 10.0) as usize;
        let x = sin(angle) * (cube_out(reach) * 32.0);
        let y = cos(angle) * reach * 8.0;
        stage.act(Action::SpinFrame(image));
        stage.act(Action::PlacePlayer { at: shifted(center, -x, -y), shake: false });
        stage.double(her, |her| {
            her.view.frame = Some((image + 7) % TURN);
            her.view.position = shifted(center, x, y);
        });
        angle -= delta * 2.0;
        if angle <= 0.0 {
            angle += TAU;
        }
        frame().await;
    }
}

// ---------------------------------------------------------------------------
// Badeline's orbs
// ---------------------------------------------------------------------------

/// Badeline throws the player up. The last throw of an orb leaves the room.
async fn throw_up(stage: Shared, which: usize) {
    let orb = |change: &dyn Fn(&mut Orb)| change(&mut stage.get().orbs[which]);
    let (at, is_last) = {
        let orb = &mut stage.get().orbs[which];
        orb.holds = true;
        orb.view.travelling = true;
        orb.view.node += 1;
        orb.view.look = None;
        orb.view.collidable = false;
        (orb.view.position, orb.view.node >= orb.nodes.len())
    };
    let event = if is_last {
        "event:/char/badeline/booster_final"
    } else {
        "event:/char/badeline/booster_begin"
    };
    stage.sound(event, at);
    stage.act(Action::BeginOrb);
    let Body {
        dashes, max_dashes, ..
    } = stage.body();
    if max_dashes > 1 {
        stage.set_dashes(1);
    } else if dashes < max_dashes {
        stage.set_dashes(max_dashes);
    }
    let feet = stage.feet();
    let side = match sign(feet.x - at.x) {
        0 => -1,
        side => side,
    };
    let her = stage.add_double(at, facing(side));
    stage.act(Action::Face(facing(-side)));
    let aside = side as f32 * 4.0;
    let (player_to, her_to) = (shifted(at, aside, -3.0), shifted(at, -aside, 3.0));
    stage
        .over(0.2, |progress| {
            let to = lerp_point(feet, player_to, progress);
            if !stage.body().dead {
                stage.act(Action::PullPlayer(to));
            }
            stage.double(her, |her| {
                her.view.position = lerp_point(at, her_to, progress);
            });
        })
        .await;
    if is_last {
        let (feet, camera) = (stage.feet(), stage.get().input.camera);
        let focus = point(
            (feet.x - camera.x).clamp(120.0, 200.0),
            (feet.y - camera.y).clamp(60.0, 120.0),
        );
        let zooming = stage.clone();
        stage.spawn(Owner::Boosts, async move {
            zooming.zoom_to(focus, 1.5, 0.18).await;
        });
        stage.get().time_rate = 0.5;
    } else {
        stage.sound("event:/char/badeline/booster_throw", at);
    }
    stage.double(her, |her| her.view.animation = "boost");
    stage.wait(0.1).await;
    if !stage.body().dead {
        stage.act(Action::LowerPlayer(5.0));
    }
    stage.wait(0.1).await;
    stage.shake((0.0, 0.0), 0.3);
    orb(&|orb| orb.holds = false);
    if !is_last {
        stage.spawn(Owner::Boosts, vanish(stage.clone(), her));
        stage.act(Action::BadelineLaunch { at_x: at.x });
        send_on(&stage, which);
        stage.shake((0.0, -1.0), 0.3);
        stage.burst(at, 0.4, (8.0, 32.0), 0.5);
        return;
    }
    // The original means to take Badeline away and to give the second dash
    // back here too, but by then the orb that would do it is gone.
    stage.act(Action::Effect(Effect::Freeze(0.1)));
    frame().await;
    stage.act(Action::Flash {
        opacity: 0.5,
        player_in_front: true,
    });
    stage.shake((0.0, -1.0), 0.6);
    stage.burst(at, 0.6, (8.0, 64.0), 0.5);
    stage.get().zoom = Zoom::default();
    stage.act(Action::Play("launch"));
    stage.act(Action::SummitLaunch { at_x: at.x });
    stage.get().time_rate = 1.0;
    stage.burst(at, 0.5, (24.0, 96.0), 0.4);
    stage.emit(Particle::Vanish, 12, at, 6.0);
    stage.get().is_locked = false;
    stage.act(Action::OffsetCamera(point(0.0, -16.0)));
    orb(&|orb| orb.gone = true);
}

/// Gives the second dash back as the player flies, and takes Badeline away.
async fn vanish(stage: Shared, her: Id) {
    let mut left = 0.15 - stage.delta();
    while left > 0.0 {
        frame().await;
        left -= stage.delta();
    }
    let Body {
        dashes, max_dashes, ..
    } = stage.body();
    if dashes < max_dashes {
        stage.set_dashes(dashes + 1);
    }
    stage.remove_double(her);
    stage.burst(stage.double_at(her), 0.25, (8.0, 32.0), 0.5);
}

/// The orb goes on to its next stop.
fn send_on(stage: &Shared, which: usize) {
    let (from, to, right) = {
        let stage = &mut *stage.get();
        let orb = &mut stage.orbs[which];
        let (from, to) = (orb.view.position, orb.nodes[orb.view.node]);
        orb.view.look = Some(BoostLook::Stretched {
            scale: (1.0, 1.0),
            rotation: (to.y - from.y).atan2(to.x - from.x),
        });
        (from, to, stage.bounds.right() as f32)
    };
    stage.act(Action::StartBoostSound { boost: which });
    let seconds = (distance(from, to) / 320.0).min(3.0);
    let moving = stage.clone();
    stage.spawn(Owner::Boosts, async move {
        let mut left = seconds;
        loop {
            left -= moving.delta();
            let eased = sine_in_out(1.0 - left.max(0.0) / seconds);
            let at = lerp_point(from, to, eased);
            let there_and_back = 1.0 - (eased * 2.0 - 1.0).abs();
            {
                let view = &mut moving.get().orbs[which].view;
                view.position = at;
                if let Some(BoostLook::Stretched { scale, .. }) = &mut view.look {
                    *scale = (1.0 + there_and_back * 2.0, 1.0 - there_and_back * 0.75);
                }
            }
            let clock = moving.get().input.clock;
            if eased < 0.9 && scene_interval(clock, moving.delta(), 0.03) {
                moving.act(Action::BoostTrail { boost: which });
                moving.emit(Particle::BoostMove, 1, at, 4.0);
            }
            if left <= 0.0 {
                break;
            }
            frame().await;
        }
        {
            let orb = &mut moving.get().orbs[which];
            if to.x >= right {
                orb.gone = true;
                return;
            }
            orb.view.travelling = false;
            orb.view.collidable = true;
            orb.view.look = Some(BoostLook::Orb {
                lean: Point::default(),
            });
        }
        moving.sound("event:/char/badeline/booster_reappear", to);
    });
}

impl Shared {
    /// What the orb of this index does by itself each tick.
    fn update_orb(&self, which: usize) {
        let stage = &mut *self.get();
        let (body, clock, delta) = (stage.body(), stage.input.clock, stage.delta);
        let orb = &mut stage.orbs[which];
        let at = orb.view.position;
        if matches!(orb.view.look, Some(BoostLook::Orb { .. }))
            && scene_interval(clock, delta, 0.05)
        {
            stage.actions.push(Action::Particles {
                kind: Particle::BoostGlow,
                count: 1,
                at,
                spread: point(3.0, 3.0),
            });
        }
        if orb.holds && !body.dead {
            stage.actions.push(Action::StopPlayer);
        }
        if orb.view.travelling || body.dead {
            return;
        }
        if let Some(BoostLook::Orb { lean }) = &mut orb.view.look {
            let middle = body.center();
            let way = point(middle.x - at.x, middle.y - at.y);
            let away = length(way);
            let reach = 12.0 * (1.0 - ((away - 16.0) / 48.0).clamp(0.0, 1.0));
            let scale = if away == 0.0 { 0.0 } else { reach / away };
            *lean = approach_point(*lean, point(way.x * scale, way.y * scale), 32.0 * delta);
        }
    }

    /// The orb that the player has met takes them. In a tick in which they had
    /// no step of their own, nobody has asked yet, so this does.
    fn touch_orbs(&self) {
        let met = {
            let stage = &mut *self.get();
            let is_free = stage.puppet.is_none() && !stage.look.dead;
            let asked = stage.met.take();
            asked
                .unwrap_or_else(|| stage.orb_met_by(&stage.look))
                .filter(|_| is_free)
        };
        if let Some(which) = met {
            self.spawn(Owner::Boosts, throw_up(self.clone(), which));
        }
    }
}

// ---------------------------------------------------------------------------
// The ending
// ---------------------------------------------------------------------------

async fn talk_to_granny(stage: Shared, at: Point) {
    // DummyWalkToExact stops at the requested pixel, unlike the summit ending.
    let target = at.x - 16.0;
    while stage.feet().x != target {
        let dx = target - stage.feet().x;
        let delta = stage.delta();
        let mut blocked = false;
        stage.puppet(|p, world| {
            let side = sign(dx);
            blocked = world.solid_at(p.actor.rect.offset(side, 0)).is_some();
            p.walks = true;
            p.facing = facing(side);
            p.speed.x = approach(p.speed.x, side as f32 * WALK_SPEED, 1000.0 * delta)
                .clamp(-dx.abs() / delta, dx.abs() / delta);
        });
        if blocked {
            break;
        }
        frame().await;
    }
    stage.puppet(|p, _| {
        p.walks = false;
        p.speed.x = 0.0;
        p.facing = Facing::Right;
        p.act("idle");
    });
    stage.wait(0.5).await;
    let camera = stage.get().input.camera;
    let focus = shifted(at, -camera.x, -camera.y - 32.0);
    nested(stage.zoom_to(focus, 2.0, 0.5)).await;
    let words = {
        let s = stage.get();
        s.texts.granny[s.conversation].clone()
    };
    stage.say(words, 2).await;
    stage
        .over(0.5, |t| {
            stage.get().zoom.factor = lerp(2.0, 1.0, sine_in_out(t))
        })
        .await;
    stage.get().zoom = Zoom::default();
    stage.end_scene(false);
}

async fn talk_at_the_top(stage: Shared, target: Point) {
    stage.act(Action::StopMusic);
    // The player is taken a tick before they walk.
    stage.puppet(|_, _| ());
    nested(stage.walk_to(target.x, 1.0)).await;
    stage.wait(0.25).await;
    let camera = stage.clone();
    stage.spawn(Owner::Scene, async move {
        let to = shifted(target, -160.0, -130.0);
        camera.camera_to(to, 3.0).await;
    });
    stage.puppet(|player, _| player.facing = Facing::Right);
    stage.wait(1.0).await;
    stage.puppet(|player, _| player.act("idle"));
    stage.set_dashes(1);
    stage.get().look.max_dashes = 1;
    stage.act(Action::SetMaxDashes(1));
    let middle = stage.body().center();
    let her = stage.add_double(middle, Facing::Right);
    stage.emit(Particle::Split, 16, middle, 6.0);
    stage.burst(middle, 0.4, (8.0, 32.0), 0.5);
    stage.sound("event:/char/badeline/maddy_split", stage.feet());
    let to = shifted(target, -10.0, -30.0);
    nested(async {
        stage.float_to(her, to, false).await;
        stage.double(her, |her| her.view.facing = Facing::Right);
    })
    .await;
    stage.wait(0.5).await;
    let text = stage.get().texts.ending.clone();
    stage.say(text, 3).await;
    stage.wait(1.0).await;
    stage.end_scene(false);
}

/// What the ending's dialog waits for, by its place in the text.
async fn run_cue(stage: Shared, cue: Cue) {
    if matches!(stage.get().scene, Some(Scene::Granny { .. })) {
        stage.get().granny.as_mut().unwrap().set_laughing(cue == 0);
        frame().await;
        return;
    }
    match cue {
        0 => stage.wait(3.0).await,
        1 => {
            stage.wait(0.5).await;
            stage.puppet(|player, _| player.animates = true);
            nested(stage.walk_to(stage.feet().x + 16.0, 0.25)).await;
            stage.wait(0.1).await;
            stage.puppet(|player, _| player.act("sitDown"));
            stage.wait(1.0).await;
        }
        _ => {
            let Some(her) = stage.get().doubles.last().map(|her| her.id) else {
                return;
            };
            let face = |side| stage.double(her, |her| her.view.facing = side);
            stage.wait(0.5).await;
            face(Facing::Left);
            stage.wait(1.0).await;
            face(Facing::Right);
            stage.wait(1.0).await;
            let camera = stage.clone();
            stage.spawn(Owner::Scene, async move {
                let to = shifted(camera.get().input.camera, 88.0, 0.0);
                camera.camera_to(to, 6.0).await;
            });
            stage.double(her, |her| her.float_speed = 40.0);
            let to = shifted(stage.feet(), -10.0, -4.0);
            nested(stage.float_to(her, to, true)).await;
            stage.wait(0.5).await;
        }
    }
}

/// The textbox's view of the scene that talks through it.
struct Talk<'a> {
    stage: &'a Shared,
    cues: usize,
    running: &'a mut Option<Script>,
    portraits: &'a mut dyn Portraits,
}

impl Host for Talk<'_> {
    fn continue_pressed(&self) -> bool {
        self.stage.get().input.confirm
    }

    fn trigger_count(&self) -> usize {
        self.cues
    }

    fn step_trigger(&mut self, index: usize) -> bool {
        let start = || -> Script { Box::pin(run_cue(self.stage.clone(), index)) };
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
// A room
// ---------------------------------------------------------------------------

/// The Summit's story in one room. See the module's documentation.
#[derive(Clone)]
pub struct Summit {
    stage: Shared,
    skip: Option<Script>,
}

impl Summit {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        let stage = &mut *self.stage.get();
        tour.all("summit orb", stage.orbs.iter_mut().map(|it| &mut it.view.position));
        tour.all("summit badeline", stage.doubles.iter_mut().map(|it| &mut it.view.position));
    }

    /// A copy with a stage of its own. Scripts do not come along: see
    /// [`crate::runtime::copy_whole`].
    pub(crate) fn copy(&self) -> Summit {
        Summit {
            stage: self.stage.copy(),
            skip: self.skip.clone(),
        }
    }

    pub fn load(room: &Room, session: &Session, texts: Rc<Texts>) -> Result<Summit, String> {
        let bounds = Rect::new(
            room.bounds.x,
            room.bounds.y,
            room.bounds.width,
            room.bounds.height,
        );
        let placed = |at: Point| shifted(at, bounds.x as f32, bounds.y as f32);
        let mut granny = None;
        let mut managers = Vec::new();
        let mut orbs = Vec::new();
        for entity in &room.entities {
            let position = placed(entity.position);
            match entity.name.as_str() {
                "npc" if entity.attributes.text("npc").as_deref() == Some("granny_07x") => {
                    granny = Some(crate::ridge::Granny::new(position));
                }
                "SummitBackgroundManager" => {
                    let key = entity.attributes.text("cutscene").unwrap_or_default();
                    let named = |name: &&str| name.eq_ignore_ascii_case(&key);
                    let line = ASCENTS.iter().position(|name| named(&name));
                    if line.is_none() && !key.is_empty() {
                        return Err(format!("{}: no ascent says {key}", room.name));
                    }
                    managers.push(Manager {
                        view: Ascent {
                            index: entity.attributes.int("index").unwrap_or(0),
                            position,
                            fade: 0.0,
                            white: 0.0,
                            launched: false,
                        },
                        is_intro: entity.attributes.bool("intro_launch").unwrap_or(false),
                        line,
                    });
                }
                "badelineBoost" => {
                    let stops = entity.nodes.iter().map(|node| placed(*node));
                    orbs.push(Orb {
                        sprite: BoostSprite::default(),
                        nodes: std::iter::once(position).chain(stops).collect(),
                        view: Boost {
                            position,
                            node: 0,
                            collidable: true,
                            travelling: false,
                            look: Some(BoostLook::Orb {
                                lean: Point::default(),
                            }),
                        },
                        locks_camera: entity.attributes.bool("lockCamera").unwrap_or(true),
                        holds: false,
                        gone: false,
                    });
                }
                _ => {}
            }
        }
        let starts_ending = |trigger: &&crate::maps::Entity| {
            trigger.name == "eventTrigger"
                && trigger.attributes.text("event").as_deref() == Some(ENDING_EVENT)
        };
        let ending = room.triggers.iter().find(starts_ending).map(|trigger| {
            let at = placed(trigger.position);
            Rect::new(at.x as i32, at.y as i32, trigger.width, trigger.height)
        });
        let is_locked = orbs.iter().any(|orb| orb.locks_camera);
        let count = managers.len();
        let nobody = Rect::new(0, 0, 0, 0);
        let stage = Shared(Rc::new(RefCell::new(Stage {
            texts,
            granny,
            conversation: 0,
            hover: 0.0,
            cooldown: 0.0,
            input: Input::default(),
            delta: DELTA,
            bounds,
            world: World::default(),
            look: Body {
                position: Point::default(),
                hitbox: nobody,
                hurtbox: nobody,
                facing: Facing::Right,
                speed: Vec2::ZERO,
                remainder: [0.0; 2],
                animation: "",
                dashes: session.inventory.dashes,
                max_dashes: session.inventory.dashes,
                dead: false,
            },
            puppet: None,
            met: None,
            managers,
            orbs,
            doubles: Vec::new(),
            new_doubles: Vec::new(),
            old_doubles: Vec::new(),
            next_double: 0,
            speech: None,
            new_speech: None,
            scripts: Default::default(),
            new_scene: None,
            scene: None,
            in_cutscene: false,
            origin: None,
            ending,
            zoom: Zoom::default(),
            wipe: None,
            has_left: false,
            time_rate: 1.0,
            camera_floor: f32::INFINITY,
            is_locked,
            actions: Vec::new(),
        })));
        for which in 0..count {
            stage.spawn(Owner::Managers, ascend(stage.clone(), which));
        }
        Ok(Summit { stage, skip: None })
    }

    /// The first half of a tick, up to the player.
    pub fn before_player(
        &mut self,
        input: Input,
        player: &Player,
        world: &mut World,
    ) -> Vec<Action> {
        {
            let stage = &mut *self.stage.get();
            stage.input = input;
            // A gem can advance the rate before the player's turn. Its
            // change applies next tick, so use the step sampled at tick start.
            stage.delta = if player.step != DELTA {
                player.step
            } else {
                DELTA * stage.time_rate
            };
            stage.met = None;
            stage.look_at(player);
            std::mem::swap(world, &mut stage.world);
        }
        self.stage.settle();
        if self.skip.is_none() {
            self.stage.run_scripts(Owner::Managers);
        }
        {
            // The view never sinks back below where it was, once it follows
            // the player there.
            let stage = &mut *self.stage.get();
            if stage.puppet.is_none() {
                stage.camera_floor = stage.camera_floor.min(input.camera.y + 180.0);
            }
        }
        self.finish(world)
    }

    /// The player's own step ends with this question, before the room's edges and
    /// the wind move them on. Leave it out in a tick without such a step:
    /// [`Summit::update`] asks by itself then.
    pub fn touch(&mut self, player: &Player) {
        let stage = &mut *self.stage.get();
        let look = Body::look(player, stage.input.animation);
        stage.met = Some(stage.orb_met_by(&look));
    }

    /// The second half of a tick. `input` differs from the first half's in the
    /// camera and the animation, if the player has moved meanwhile.
    pub fn update(
        &mut self,
        input: Input,
        player: &Player,
        world: &mut World,
        portraits: &mut dyn Portraits,
    ) -> Vec<Action> {
        {
            let stage = &mut *self.stage.get();
            stage.input = input;
            stage.look_at(player);
            std::mem::swap(world, &mut stage.world);
        }
        // Nobody else has a turn in the tick that ends a skip, either.
        if let Some(skip) = &mut self.skip {
            if resume(skip) {
                self.skip = None;
                self.stage.get().in_cutscene = false;
            }
        } else {
            self.update_entities(portraits);
        }
        let gone = {
            let mut stage = self.stage.get();
            let is_gone = stage.wipe.as_mut().is_some_and(Wipe::update);
            is_gone.then(|| stage.wipe.take()).flatten()
        };
        if gone.is_some_and(|wipe| wipe.leaves) {
            self.stage.leave_chapter();
        }
        self.finish(world)
    }

    /// Everything that comes after the player, in the original's order.
    fn update_entities(&self, portraits: &mut dyn Portraits) {
        {
            let stage = &mut *self.stage.get();
            let delta = stage.delta;
            if let Some(puppet) = &mut stage.puppet {
                puppet.update(&stage.world, delta);
            }
            let hitbox = stage.body().hitbox;
            let enters = |ending: &mut Rect| !stage.look.dead && hitbox.overlaps(*ending);
            if let Some(ending) = stage.ending.take_if(enters) {
                let target = point(
                    ending.x as f32 + ending.width as f32 / 2.0,
                    ending.bottom() as f32,
                );
                stage.new_scene = Some(Scene::Ending { target });
            }
        }
        self.stage.touch_orbs();
        self.stage.run_scripts(Owner::Scene);
        {
            let stage = &mut *self.stage.get();
            let speech = stage.speech.as_ref();
            if let Some(granny) = &mut stage.granny {
                if let Some(effect) = granny.tick_laughter() {
                    stage.actions.push(Action::Effect(effect));
                }
            }
            let mood = speech.and_then(|speech| mood(speech.textbox.portrait()?));
            for double in &mut stage.doubles {
                double.update(mood, stage.delta);
            }
        }
        self.update_speech(portraits);
        let count = self.stage.get().orbs.len();
        for which in 0..count {
            self.stage.update_orb(which);
        }
        self.stage.run_scripts(Owner::Boosts);
    }

    fn update_speech(&self, portraits: &mut dyn Portraits) {
        let Some(mut speech) = self.stage.get().speech.take() else {
            return;
        };
        let delta = self.stage.delta();
        let mut talk = Talk {
            stage: &self.stage,
            cues: speech.cues,
            running: &mut speech.cue,
            portraits,
        };
        speech.textbox.update(DELTA, delta, &mut talk);
        self.stage.get().speech = Some(speech);
    }

    fn finish(&self, world: &mut World) -> Vec<Action> {
        let stage = &mut *self.stage.get();
        std::mem::swap(world, &mut stage.world);
        if let Some(puppet) = &stage.puppet {
            stage.actions.push(Action::PosePlayer(puppet.pose()));
        }
        std::mem::take(&mut stage.actions)
    }

    /// Lets a scene that the last tick asked for begin before the level looks at
    /// the pause button, so that the pause menu offers to skip it. Its script
    /// still starts with the tick. The last one completes the chapter at once.
    pub fn open_scene(&mut self) -> Vec<Action> {
        self.stage.settle();
        std::mem::take(&mut self.stage.get().actions)
    }

    /// Starts to skip the running scene, as the pause menu offers. The next
    /// tick closes the screen. Returns false if there is nothing to skip.
    pub fn skip_cutscene(&mut self) -> bool {
        if self.skip.is_some() || self.stage.get().scene.is_none() {
            return false;
        }
        let stage = &mut *self.stage.get();
        stage.time_rate = 1.0;
        stage.speech = None;
        stage.new_speech = None;
        if matches!(stage.scene, Some(Scene::Ending { .. })) {
            stage.actions.push(Action::StopGameplaySounds);
        }
        self.skip = Some(Box::pin(skip(self.stage.clone())));
        true
    }

    /// Puts back what outlives the room, and opens the screen after a launch.
    /// Call it once the transition is over, or as a respawn replaces the room,
    /// and then drop this.
    pub fn leave(&mut self) -> Vec<Action> {
        let stage = self.stage.get();
        let mut actions = Vec::new();
        for Manager { view, is_intro, .. } in &stage.managers {
            let index = view.index;
            actions.push(Action::SetFlag(format!("bgswap_{index}"), false));
            actions.push(Action::SetFlag(format!("beginswap_{index}"), false));
            let opening = match index {
                _ if *is_intro => Some(Opening::Mountain),
                0..=4 => Some(Opening::Chapter(index as usize + 1)),
                5 => Some(Opening::Chapter(7)),
                _ => None,
            };
            if view.launched {
                actions.extend(opening.map(Action::OpenFromWhite));
            }
        }
        actions
    }

    // What the level asks each tick

    pub(crate) fn granny_talk(&mut self, player: &Player, pressed: bool) -> bool {
        let stage = &mut *self.stage.get();
        let Some(granny) = &stage.granny else {
            return false;
        };
        let at = granny.position;
        let area = Rect::new(at.x as i32 - 20, at.y as i32 - 8, 40, 8);
        let hit = player.hitbox();
        let dx = at.x - player.position().0 as f32;
        let hovering = stage.conversation < 2
            && !stage.in_cutscene
            && stage.new_scene.is_none()
            && player.state() == State::Normal
            && player.on_ground()
            && Rect::new(hit.x, hit.y, hit.width, hit.height).overlaps(area)
            && player.position().1 < area.bottom() + 4
            && (dx.abs() <= 16.0 || player.facing.sign() == sign(dx));
        let was_lit = stage.hover > 0.1;
        stage.hover = if hovering { stage.hover + DELTA } else { 0.0 };
        let talks = hovering && pressed && stage.cooldown <= 0.0;
        if talks {
            stage.new_scene = Some(Scene::Granny { at });
            stage.cooldown = 0.1;
        }
        if hovering {
            stage.cooldown -= DELTA;
        }
        let lit = stage.hover > 0.1;
        if !stage.in_cutscene && was_lit != lit {
            let event = if lit {
                "event:/ui/game/hotspot_main_in"
            } else {
                "event:/ui/game/hotspot_main_out"
            };
            stage.actions.push(Action::Effect(Effect::Sound {
                event,
                position: Point::default(),
                parameters: Vec::new(),
            }));
        }
        talks
    }

    pub(crate) fn prompt(&self) -> Option<crate::triggers::Prompt> {
        let stage = self.stage.get();
        let at = stage.granny.as_ref()?.position;
        (stage.hover > 0.0 && stage.conversation < 2).then_some(crate::triggers::Prompt {
            at: shifted(at, 0.0, -24.0),
            is_lit: stage.hover > 0.1,
        })
    }

    /// A scene moves the player, so leave `Player::update` out.
    pub fn directs_player(&self) -> bool {
        self.stage.get().puppet.is_some()
    }

    pub fn in_cutscene(&self) -> Option<Cutscene> {
        let stage = self.stage.get();
        if !stage.in_cutscene {
            return None;
        }
        Some(match stage.scene {
            Some(Scene::Granny { .. }) => Cutscene::Granny,
            Some(Scene::Ending { .. }) => Cutscene::Ending,
            _ => Cutscene::Ascent,
        })
    }

    pub fn skipping(&self) -> bool {
        self.skip.is_some()
    }

    pub(crate) fn set_gem_rate(&mut self, rate: f32) {
        self.stage.get().time_rate = rate;
    }

    /// How fast everything but the screen's fades runs. Ask before the tick.
    pub fn time_rate(&self) -> f32 {
        self.stage.get().time_rate
    }

    /// While an orb leads the way, the lowest and the highest that the top of
    /// the view may be: the camera heads for its usual target, clamped to the
    /// room, then `min` the first and `max` the second. All the while the
    /// player cannot leave the view at its top, and dies below it unless it is
    /// within four pixels of the room's bottom.
    pub fn camera_limits(&self) -> Option<(f32, f32)> {
        let stage = self.stage.get();
        let bottom = (stage.bounds.bottom() - 180) as f32;
        let mut locks = stage.orbs.iter().filter(|orb| orb.locks_camera);
        let ceiling = locks.next().map_or(f32::NEG_INFINITY, |orb| {
            (orb.view.position.y - 160.0).min(bottom)
        });
        stage.is_locked.then_some((stage.camera_floor, ceiling))
    }

    /// How far a launch's sky covers the room. Snow shows at 1 less this, and
    /// bloom gains a tenth of it.
    pub fn fade(&self) -> f32 {
        let stage = self.stage.get();
        let fades = stage.managers.iter().map(|manager| manager.view.fade);
        fades.fold(0.0, f32::max)
    }

    // For drawing

    pub fn zoom(&self) -> Zoom {
        self.stage.get().zoom
    }

    /// Opacity of the black over the whole screen.
    pub fn darkness(&self) -> f32 {
        let stage = self.stage.get();
        if stage.has_left {
            return 1.0;
        }
        stage.wipe.as_ref().map_or(0.0, Wipe::opacity)
    }

    pub fn draw_with(&self, run: impl FnOnce(Cast<'_>)) {
        let stage = self.stage.get();
        let ascents: Vec<_> = stage.managers.iter().map(|it| it.view).collect();
        let boosts: Vec<_> = stage.orbs.iter().map(|it| it.view).collect();
        let badelines: Vec<_> = stage.doubles.iter().map(|it| it.view).collect();
        run(Cast {
            granny: stage.granny.as_ref(),
            ascents: &ascents,
            boosts: &boosts,
            badelines: &badelines,
            textbox: stage.speech.as_ref().map(|speech| &speech.textbox),
        });
    }
}

// ---------------------------------------------------------------------------
// The height
// ---------------------------------------------------------------------------

/// How many ascents have a height to show. The first launch and the B-Side's
/// last only lift the view.
const HEIGHTS: i32 = 6;

/// What a [`HeightDisplay`] asks of the level.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HeightAction {
    /// Put the view's top here.
    MoveCamera(f32),
    /// `event:/game/07_summit/altitude_count`
    Count,
    /// The music goes on to this `progress`. Only the A-Side's does, so do
    /// nothing on another side.
    SetProgress(i32),
    /// The music becomes `event:/music/lvl7/final_ascent`, on the A-Side.
    PlayFinalAscent,
}

/// What the level shows a [`HeightDisplay`] each tick.
#[derive(Clone, Copy, Debug)]
pub struct Arrival {
    /// The player is in another room than the one that made the display, and
    /// has not died.
    pub is_there: bool,
    /// As the last tick left them.
    pub on_ground: bool,
    pub room_bottom: i32,
    pub delta: f32,
}

/// Lifts the view into the next part of the mountain and counts up to its
/// height. Update it before the player, on every tick that is neither frozen
/// nor part of a transition, and keep it until [`HeightDisplay::is_over`]. Its
/// view replaces the one that follows the player.
///
/// The words are `CH7_HEIGHT_` and [`HeightDisplay::index`] in capitals, with
/// [`HeightDisplay::number`] for `{X}`, centred on the 1920x1080 screen in a
/// black box 64 by 32 larger than them. They have 1.2 times their size plus a
/// fifth of the pulse. The box and the words are as tall, and the words as
/// opaque, as the sine ease of `ease`. Without a number there is nothing to
/// draw.
#[derive(Clone)]
pub struct HeightDisplay {
    index: i32,
    height: f32,
    number: f32,
    ease: f32,
    pulse: f32,
    step: HeightStep,
    /// How far the view has come up, once it does.
    rise: Option<f32>,
    is_held: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum HeightStep {
    Leaving,
    Holding(f32),
    Opening,
    Counting,
    Pulsing,
    Showing(f32),
    Closing,
    Over,
}

impl HeightDisplay {
    pub fn new(index: i32) -> HeightDisplay {
        let shows = (0..HEIGHTS).contains(&index);
        HeightDisplay {
            index,
            height: if shows {
                (index + 1) as f32 * 500.0
            } else {
                0.0
            },
            number: if shows { index as f32 * 500.0 } else { 0.0 },
            ease: 0.0,
            pulse: 0.0,
            step: HeightStep::Leaving,
            rise: None,
            is_held: false,
        }
    }

    pub fn update(&mut self, arrival: Arrival) -> Vec<HeightAction> {
        let Arrival { delta, .. } = arrival;
        let mut actions = Vec::new();
        if self.ease > 0.0 {
            let speed = match self.height - self.number {
                left if left > 100.0 => 1000.0,
                left if left > 25.0 => 200.0,
                left if left > 5.0 => 50.0,
                left if left > 0.0 => 10.0,
                _ => 0.0,
            };
            self.number = if speed == 0.0 {
                self.height
            } else {
                advance(self.number, delta, 1.0 / speed)
            };
        }
        let rest = (arrival.room_bottom - 180) as f32;
        if self.is_held {
            actions.push(HeightAction::MoveCamera(rest + 64.0));
        }
        self.step(arrival, &mut actions);
        // The view first rises on the tick after it is told to.
        if let Some(rise) = &mut self.rise {
            if *rise >= 1.0 {
                self.rise = None;
            } else if *rise >= 0.0 {
                let y = rest + 64.0 * (1.0 - cube_out(*rise));
                actions.push(HeightAction::MoveCamera(y));
                *rise += delta * 1.5;
            } else {
                *rise = 0.0;
            }
        }
        actions
    }

    fn step(&mut self, arrival: Arrival, actions: &mut Vec<HeightAction>) {
        let Arrival { delta, .. } = arrival;
        loop {
            match &mut self.step {
                HeightStep::Leaving if arrival.is_there => {
                    match self.index + 1 {
                        progress @ 1..=5 => actions.push(HeightAction::SetProgress(progress)),
                        6.. => actions.push(HeightAction::PlayFinalAscent),
                        _ => {}
                    }
                    self.is_held = true;
                    self.step = HeightStep::Holding(0.1);
                    return;
                }
                HeightStep::Holding(left) if *left > 0.0 => {
                    *left -= delta;
                    return;
                }
                HeightStep::Holding(_) => {
                    // Below 0 it waits for the next tick.
                    self.rise = Some(-1.0);
                    self.is_held = false;
                    if (0..HEIGHTS).contains(&self.index) {
                        actions.push(HeightAction::Count);
                    }
                    self.step = HeightStep::Opening;
                }
                HeightStep::Opening => {
                    self.ease = advance(self.ease, delta, 0.15);
                    if self.ease < 1.0 {
                        return;
                    }
                    self.step = HeightStep::Counting;
                }
                HeightStep::Counting if self.number < self.height && !arrival.on_ground => return,
                HeightStep::Counting => {
                    self.number = self.height;
                    self.pulse = 1.0;
                    self.step = HeightStep::Pulsing;
                }
                HeightStep::Pulsing => {
                    self.pulse = advance(self.pulse, -delta, 0.25);
                    if self.pulse > 0.0 {
                        return;
                    }
                    self.pulse = 0.0;
                    self.step = HeightStep::Showing(1.0);
                    return;
                }
                HeightStep::Showing(left) if *left > 0.0 => {
                    *left -= delta;
                    return;
                }
                HeightStep::Showing(_) => self.step = HeightStep::Closing,
                HeightStep::Closing => {
                    self.ease = advance(self.ease, -delta, 0.15);
                    if self.ease <= 0.0 {
                        self.step = HeightStep::Over;
                    }
                    return;
                }
                HeightStep::Leaving | HeightStep::Over => return,
            }
        }
    }

    pub fn index(&self) -> i32 {
        self.index
    }

    /// The number to show, if any.
    pub fn number(&self) -> Option<i32> {
        let shows = (0..HEIGHTS).contains(&self.index) && self.ease > 0.0;
        shows.then_some(self.number as i32)
    }

    pub fn ease(&self) -> f32 {
        self.ease
    }

    pub fn pulse(&self) -> f32 {
        self.pulse
    }

    pub fn is_over(&self) -> bool {
        self.step == HeightStep::Over
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refill_and_boost_intervals_keep_the_unrounded_previous_time() {
        // The stored clock rounds up to 3.4. Subtracting the next step
        // lands just below beat 34 again, so both updates emit.
        let mut clock = 3.4_f32;
        for _ in 0..2 {
            assert!(scene_interval(clock, DELTA, 0.1));
            assert!(scene_interval(clock, DELTA, 0.05));
            clock += DELTA;
        }
        // Both quotients at 3.5 are just short of the next integer.
        for period in [0.1, 0.05] {
            assert!(!scene_interval(3.5, DELTA, period));
            assert!(scene_interval(3.5 + DELTA, DELTA, period));
        }
    }

    #[test]
    fn dash_and_shake_sample_the_crossing_after_four_seconds() {
        let clock = f32::from_bits(0x4080_8888);
        let mut sky = Sky::default();
        let mut player = Player::new((0, 0), Default::default());
        player.motion_particle = Some(MotionParticle::Dash);
        sky.begin_tick(clock, DELTA, false);
        let mut expected = sky.random.clone();
        sky.player_turn(&player, &[]);
        for _ in 0..6 {
            expected.next();
        }
        assert_eq!(sky.random.clone().next(), expected.clone().next());
        sky.shake_for(0.3);
        sky.finish_tick(clock, false, ScreenShake::Half);
        let _ = expected.shake_vector();
        assert_eq!(sky.random.next(), expected.next());
    }

    #[test]
    fn level_seed_and_dust_noise_share_the_transition_clock() {
        let mut sky = Sky::default();
        let mut expected = Random::new(1);
        for tick in 1..=120 {
            let transitioning = tick <= 60;
            sky.begin_tick(tick as f32 * DELTA, DELTA, transitioning);
            assert_eq!(sky.glitch_seed, expected.next_f32());
            if !transitioning {
                sky.after_player(DELTA);
            }
            if tick % 60 == 0 {
                expected.next();
                expected.next();
            }
            assert_eq!(sky.random.clone().next(), expected.clone().next());
        }
    }

    #[test]
    fn player_particles_use_impact_speed_and_scene_intervals() {
        let mut sky = Sky::default();
        let mut player = Player::new((0, 0), Default::default());
        let mut expected = Random::new(1);
        sky.begin_tick(DELTA, DELTA, false);
        expected.next();
        player.motion_particle = Some(MotionParticle::Dash);
        sky.player_turn(&player, &[Event::Landed(79.0)]);
        assert_eq!(sky.random.clone().next(), expected.clone().next());
        sky.begin_tick(2.0 * DELTA, DELTA, false);
        expected.next();
        sky.player_turn(&player, &[Event::Landed(80.0)]);
        player.motion_particle = Some(MotionParticle::Slide);
        sky.player_turn(&player, &[Event::Jumped(crate::player::Jump::Normal)]);
        for _ in 0..(8 * 9 + 6 + 9 + 4 * 9) {
            expected.next();
        }
        assert_eq!(sky.random.next(), expected.next());
    }

    #[test]
    fn gem_orbs_wait_for_the_next_active_turn_and_use_raw_time() {
        let mut sky = Sky::default();
        sky.begin_tick(0.1, DELTA, false);
        let mut expected = sky.random.clone();
        sky.gem();
        for _ in 0..80 {
            expected.next();
        }
        let delay = 0.7 + expected.next_f32() * 0.3;
        assert_eq!(sky.absorb_delays[0], delay);
        sky.begin_tick(0.11, DELTA / 2.0, true);
        assert_eq!(sky.absorb_delays[0], delay);
        sky.begin_tick(0.12, DELTA / 2.0, false);
        assert_eq!(sky.absorb_delays[0], delay - DELTA);
    }

    #[test]
    fn overlapping_shakes_extend_by_maximum_and_off_cancels_sampling() {
        let mut sky = Sky::default();
        sky.shake_for(0.3);
        sky.shake_for(0.1);
        assert_eq!(sky.shake_left, 0.3);
        sky.finish_tick(0.04, false, ScreenShake::Off);
        sky.finish_tick(0.08, false, ScreenShake::Half);
        assert_eq!(sky.random.next(), Random::new(1).next());
    }

    #[test]
    fn a_zip_arrival_samples_the_level_shake_until_a_directed_shake() {
        let mut sky = Sky::default();
        sky.zip_arrived();
        sky.finish_tick(0.04, false, ScreenShake::Half);
        sky.finish_tick(0.08, true, ScreenShake::Half);
        sky.finish_tick(0.12, false, ScreenShake::Half);
        let mut expected = Random::new(1);
        let _ = expected.shake_vector();
        assert_eq!(sky.random.next(), expected.next());
    }

    #[test]
    fn booster_flash_and_blink_leave_the_next_ascent_shake_in_sequence() {
        let mut sky = Sky::default();
        let mut sprite = BoostSprite::default();
        // Seed 1 selects flash after four idle cycles and blink after eight.
        // Each returns to idle without rolling the weighted chooser again.
        for _ in 0..(8 * 6 + 6 + 14) {
            sprite.update(0.08, &mut sky.random);
        }
        assert_eq!(sky.shake(point(0.0, 0.0)), point(-1.0, 1.0));
        assert_eq!(sky.shake(point(0.0, 0.0)), point(-1.0, -1.0));
    }

    #[test]
    fn the_tiles_of_broken_move_blocks_are_used_again() {
        let mut sky = Sky::default();
        let mut taken = |loose, pieces| {
            let mut from = sky.random.clone();
            sky.break_block(loose, pieces);
            let next = sky.random.clone().next();
            (0..).find(|_| from.next() == next).unwrap()
        };
        assert_eq!(taken(4, 4), 4 * (2 + 4));
        assert_eq!(taken(4, 4), 4 * 4);
        // Two broken at once need four more.
        assert_eq!(taken(8, 4), 4 * (2 + 4));
    }

    #[test]
    fn the_first_dust_of_a_level_takes_numbers_for_its_noise_once() {
        let (mut sky, mut expected) = (Sky::default(), Random::new(1));
        sky.show_dust(false);
        assert_eq!(sky.random.clone().next(), expected.clone().next());
        for _ in 0..18_432 {
            expected.next();
        }
        for _ in 0..2 {
            sky.show_dust(true);
            assert_eq!(sky.random.clone().next(), expected.clone().next());
        }
    }
}
