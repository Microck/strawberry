//! The Prologue's story: the opening text, the walk in, the falling rock, the
//! climbing bird, Granny, the collapsing bridge, the dash lesson and the end.
//!
//! [`Vignette`] is the text screen before the chapter. [`Prologue`] is the
//! story of one room. Make a new one with [`Prologue::load`] whenever a room
//! loads. Call [`Prologue::before_player`] before movement, then [`Prologue::update`]
//! after the player has moved.
//! Go on calling it while the player is dead, because that silences the bridge.
//!
//! The level keeps the player, camera, sound and save, and does what each
//! [`Action`] says. It also asks, every tick:
//!
//! - [`Prologue::time_rate`]: how fast game time runs. The bridge's end slows it
//!   to a stop. This module slows itself, so call it every tick regardless.
//! - [`Prologue::skipping`]: while true, nothing else in the level moves.
//! - [`Prologue::in_cutscene`]: the pause menu offers a skip, not a retry.
//!
//! The original runs its story as coroutines, and the frames those take are
//! part of its timing. Here they are `async` functions that [`resume`] steps
//! once a tick, so each reads like the routine it copies.

use std::cell::{RefCell, RefMut};
use std::f32::consts::PI;
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use crate::motion::Tour;
use crate::dialog::{
    self, Color, Host, Language, Layout, Metrics, Node, Portrait, SaveField, Text, Textbox,
};
use crate::entities::Effect;
use crate::maps::{self, Point, Room};
use crate::player::{Facing, Player, State, Vec2};
use crate::runtime::{Routine, DELTA, ScreenWipe};
use crate::save::Session;
use crate::solids::{Axis, PlatformId, Rect, World};

/// Set once Granny has had her say. She then laughs for good.
pub const GRANNY_FLAG: &str = "granny";

pub(crate) const WALK_SPEED: f32 = 64.0;
/// Where a skipped ending leaves the player.
const ENDING_SPOT: (i32, i32) = (2120, 40);
/// How far the camera climbs during the ending.
const ENDING_RISE: f32 = 3900.0;
/// Size of the screen that text is laid out on.
const HUD: (f32, f32) = (1920.0, 1080.0);

// ---------------------------------------------------------------------------
// What goes in and out
// ---------------------------------------------------------------------------

/// The chapter's words in the player's language, laid out once.
pub struct Texts {
    intro: Text,
    granny: Text,
    ending: Text,
    climb: String,
    hold: String,
    dash: String,
}

impl Texts {
    /// `metrics` and `line_height` are those of the language's font.
    pub fn new(
        language: &Language,
        metrics: &dyn Metrics,
        line_height: i32,
        save: Option<SaveField<'_>>,
    ) -> dialog::Result<Texts> {
        let parse = |text: &str, max_line_width, lines| {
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
            Text::parse(text, layout)
        };
        let (lines, width) = Textbox::page_size(line_height);
        Ok(Texts {
            intro: parse(language.get("CH0_INTRO"), 960, 8)?,
            granny: parse(language.get("CH0_GRANNY"), width, lines)?,
            ending: parse(language.clean("CH0_END"), 960, 4)?,
            climb: language.clean("TUTORIAL_CLIMB").into(),
            hold: language.clean("TUTORIAL_HOLD").into(),
            dash: language.clean("TUTORIAL_DASH").into(),
        })
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Input {
    /// Confirm or cancel went down this tick. It turns the textbox's pages.
    pub confirm: bool,
    /// Dash is pressed, counting the 0.08 seconds for which the original keeps a
    /// held press. Without them, a press as the sign finishes opening is lost.
    pub dash: bool,
    /// Where a dash would go now, already snapped to eight directions, so that
    /// a nearly level stick does not count as up and right. Positive y is down.
    pub aim: Vec2,
    /// The assist option, which lets a player who fell off reach the ending.
    pub invincible: bool,
    /// Left edge of the view. Birds out of sight peck without a sound.
    pub camera_x: f32,
}

/// A sound that something later moves, changes or stops. One of each plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Voice {
    BridgeRumble,
    RockShake,
    BirdFlight,
}

/// Something for the level to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Sounds, screen shake, flags, moved solids and deaths, as for entities.
    Effect(Effect),
    SkipEnding((i32, i32)),
    StartDummy,
    FacePlayer(Facing),
    WalkPlayer(Facing),
    Coast,
    EndWalk(Option<i32>),
    LeaveGranny(i32),
    /// Stop any screen shake now.
    StopShake,
    StartSound {
        voice: Voice,
        event: &'static str,
        at: Point,
        /// Lasts until [`Action::StopSound`].
        looped: bool,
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
    /// Let it fade. Harmless if it has ended.
    StopSound(Voice),
    /// Cut every sound in `bus:/gameplay_sfx`.
    StopGameplaySounds,
    /// Change the music without telling the session, so that a respawn brings
    /// back the room's own.
    PlayMusic(&'static str),
    /// Send the music past its sustain point: FMOD's `triggerCue`.
    CueMusic,
    /// Give the session's inventory its one dash. The player has just spent it.
    LearnDash,
    /// Call `SaveData::complete_area`, and lock the pause menu.
    CompleteArea,
    /// The screen is black. Save, and go to the map.
    LeaveChapter,
}

/// Where a scene puts the player.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// The middle of the feet.
    pub position: (i32, i32),
    pub speed: Vec2,
    pub facing: Facing,
    /// An animation of the `player` sprite in `Sprites.xml`.
    pub animation: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cutscene {
    Granny,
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

/// `yield return seconds`. `delta` gives the length of the current tick.
async fn wait(seconds: f32, delta: impl Fn() -> f32) {
    let mut left = seconds;
    frame().await;
    while left > 0.0 {
        left -= delta();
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

fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    from + (to - from) * amount
}

fn cube_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

fn sine_in_out(t: f32) -> f32 {
    -(PI * t.clamp(0.0, 1.0)).cos() / 2.0 + 0.5
}

/// The game's `Math.Sign`, which unlike `signum` has a zero.
fn sign(value: f32) -> i32 {
    i32::from(value > 0.0) - i32::from(value < 0.0)
}

/// Timers that the original draws from a generator seeded by the clock. A fixed
/// seed keeps replays exact. This is xorshift.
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

// ---------------------------------------------------------------------------
// Sprites
// ---------------------------------------------------------------------------

/// One animation from `Sprites.xml`.
struct Clip {
    /// Atlas images, without the frame number.
    path: &'static str,
    delay: f32,
    frames: &'static [usize],
    /// What may follow, each as likely as the others.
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

macro_rules! clip {
    ($name:ident, $path:literal, $delay:literal, $frames:expr, [$($next:ident),+]) => {
        static $name: Clip = Clip {
            path: concat!("characters/", $path),
            delay: $delay,
            frames: &$frames,
            next: &[$(&$next),+],
        };
    };
}

clip!(BIRD_IDLE, "bird/crow", 1.0, [0], [BIRD_IDLE, BIRD_PECK]);
clip!(BIRD_CROAK, "bird/crow", 0.08, run::<14>(0), [BIRD_IDLE]);
clip!(BIRD_PECK, "bird/crow", 0.08, run::<13>(14), [BIRD_IDLE]);
clip!(BIRD_JUMP, "bird/crow", 0.08, run::<7>(29), [BIRD_FLY]);
clip!(BIRD_FLY, "bird/fly", 0.1, [3, 0, 1, 2], [BIRD_FLY]);
clip!(BIRD_FALL, "bird/crow", 0.07, run::<3>(42), [BIRD_FALL]);
clip!(
    GRANNY_IDLE,
    "oldlady/idle",
    0.15,
    run::<12>(0),
    [GRANNY_IDLE]
);
clip!(
    GRANNY_LAUGH,
    "oldlady/laugh",
    0.1,
    run::<4>(0),
    [GRANNY_LAUGH]
);
clip!(
    AIR_QUOTES,
    "oldlady/quotes",
    0.16,
    run::<12>(0),
    [POINT_CANE]
);
clip!(
    POINT_CANE,
    "oldlady/quotes",
    0.16,
    run::<17>(12),
    [POINT_CANE]
);

/// A [`Clip`] being played.
#[derive(Clone)]
struct Animation {
    clip: &'static Clip,
    frame: usize,
    timer: f32,
}

impl Animation {
    fn new(clip: &'static Clip) -> Animation {
        Animation {
            clip,
            frame: 0,
            timer: 0.0,
        }
    }

    fn plays(&self, clip: &'static Clip) -> bool {
        std::ptr::eq(self.clip, clip)
    }

    /// Goes on if the clip already plays.
    fn play(&mut self, clip: &'static Clip) {
        if !self.plays(clip) {
            *self = Animation::new(clip);
        }
    }

    /// Returns whether the image changed.
    fn update(&mut self, delta: f32, random: &mut Random) -> bool {
        self.timer += delta;
        if self.timer < self.clip.delay {
            return false;
        }
        self.timer -= self.clip.delay;
        self.frame += 1;
        if self.frame == self.clip.frames.len() {
            self.frame = 0;
            let next = random.range(0.0, self.clip.next.len() as f32) as usize;
            self.clip = self.clip.next[next];
        }
        true
    }

    fn image(&self) -> (&'static str, usize) {
        (self.clip.path, self.clip.frames[self.frame])
    }
}

/// The player's contacts after movement, as the story sees them.
#[derive(Clone, Copy)]
struct Body {
    x: f32,
    y: f32,
    on_ground: bool,
    wall_left: bool,
    wall_right: bool,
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

    fn sense(&mut self, world: &World, hitbox: Rect) {
        self.on_ground = world.ground_below(hitbox, 1, true).is_some();
        self.wall_left = world.solid_at(hitbox.offset(-1, 0)).is_some();
        self.wall_right = world.solid_at(hitbox.offset(1, 0)).is_some();
    }
}

// ---------------------------------------------------------------------------
// The cast
// ---------------------------------------------------------------------------

/// Granny's laughter, floating up as letters.
#[derive(Clone, Default)]
pub struct Laughter {
    origin: Point,
    /// Where this one also sounds, if it does.
    sound_from: Option<Point>,
    enabled: bool,
    timer: f32,
    count: u32,
    /// How long each has floated, in seconds.
    letters: Vec<f32>,
}

impl Laughter {
    const FRAMES: [usize; 16] = [0, 1, 0, 1, 0, 1, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
    const DELAY: f32 = 0.15;
    const DURATION: f32 = Self::FRAMES.len() as f32 * Self::DELAY;

    fn enable(&mut self, enabled: bool) {
        if enabled && !self.enabled {
            self.timer = 0.0;
            self.count = 0;
        }
        self.enabled = enabled;
    }

    fn update(&mut self, delta: f32) {
        if self.enabled {
            self.timer -= delta;
            if self.timer <= 0.0 {
                self.letters.push(0.0);
                self.count = (self.count + 1) % 3;
                self.timer = if self.count == 0 { 1.5 } else { 0.6 };
            }
        }
        self.letters.retain(|age| *age <= Self::DURATION);
        for age in &mut self.letters {
            *age += delta;
        }
    }

    /// Where to centre each image of `characters/oldlady/ha`, and which.
    pub fn letters(&self) -> impl Iterator<Item = (Point, usize)> {
        self.letters.iter().map(|age| {
            let percent = age / Self::DURATION;
            let at = Point {
                x: self.origin.x + percent * 60.0,
                y: self.origin.y - 10.0 - (percent * 13.0).sin() * 4.0 - percent * 16.0,
            };
            let frame = ((age / Self::DELAY) as usize).min(Self::FRAMES.len() - 1);
            (at, Self::FRAMES[frame])
        })
    }
}

#[derive(Clone)]
pub struct Granny {
    pub position: Point,
    /// Whether to mirror her: she then faces left.
    pub mirrored: bool,
    animation: Animation,
    /// Her next laugh is the long one.
    first_laugh: bool,
    laugh_ready: bool,
    meeting: Meeting,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Meeting {
    Waiting,
    Queued,
    Started,
}

impl Granny {
    /// Her atlas image and frame. Its bottom centre goes on `position`.
    pub fn image(&self) -> (&'static str, usize) {
        self.animation.image()
    }

    /// Returns the laugh to play, if one starts now.
    fn laugh(&mut self) -> Option<&'static str> {
        let laughing = self.animation.plays(&GRANNY_LAUGH);
        let mut sound = None;
        if laughing && self.animation.frame == 0 && self.laugh_ready {
            self.laugh_ready = false;
            sound = Some(if self.first_laugh {
                "event:/char/granny/laugh_firstphrase"
            } else {
                "event:/char/granny/laugh_oneha"
            });
        }
        if !self.first_laugh && (!laughing || self.animation.frame > 0) {
            self.laugh_ready = true;
        }
        sound
    }
}

#[derive(Clone)]
pub struct Bird {
    pub position: Point,
    /// Where it lands.
    home: Point,
    pub facing: Facing,
    animation: Animation,
}

impl Bird {
    /// Its atlas image and frame. The image's (16, 24) goes on `position`.
    /// Mirror it when the bird faces left.
    pub fn image(&self) -> (&'static str, usize) {
        self.animation.image()
    }
}

/// Part of the sign above a bird.
#[derive(Clone, Debug, PartialEq)]
pub enum Control {
    Grab,
    Dash,
    /// An arrow. Positive y is down.
    Direction(i32, i32),
    Text(String),
}

/// The sign above a bird. It points 16 pixels above the bird's position.
#[derive(Clone, Debug, PartialEq)]
pub struct Sign {
    pub label: String,
    pub controls: Vec<Control>,
    /// How wide it has opened, from 0 to 1.
    pub scale: f32,
    open: bool,
    /// Put up this tick, so it starts to open on the next.
    fresh: bool,
}

/// One piece of the bridge.
#[derive(Clone, Debug, PartialEq)]
pub struct BridgeTile {
    /// Top left of the walkway. The image starts 8 pixels higher.
    pub x: f32,
    pub y: f32,
    pub width: i32,
    /// Left edge of its part of `scenery/bridge`, which is 52 pixels high. In a
    /// 16 pixel piece, rows 0-23, 24-35, 36-47 and 48-51 are images 0 to 3.
    pub source_x: i32,
    /// Shaking, and about to drop.
    pub shaking: bool,
    /// Seconds since it dropped. It fades to grey in the first tenth. Image `i`
    /// of a 16 pixel piece has moved down `16 * i` pixels a second and turned
    /// `2 * i` radians a second about its top middle, clockwise if `i` is odd.
    pub dropped: f32,
    platform: Option<PlatformId>,
    /// Seconds of shaking left.
    timer: f32,
    speed: f32,
}

impl BridgeTile {
    fn fall(mut self, after: f32) -> BridgeTile {
        self.shaking = true;
        self.timer = after;
        self
    }
}

/// `Next(6)` of .NET's generator with seed 1, once for each piece that has a
/// choice of images. It decides looks alone.
const BRIDGE_LOOKS: &[u8; 48] = b"102432250301154313445002414145344054503315422442";

#[derive(Clone)]
struct Bridge {
    x: f32,
    width: f32,
    /// Still up, from the left.
    standing: Vec<BridgeTile>,
    falling: Vec<BridgeTile>,
    collapsing: bool,
    /// The parts by the gap and by the far end that go early.
    near_end: bool,
    at_end: bool,
    timer: f32,
}

impl Bridge {
    fn load(entity: &maps::Entity, room: &Room, world: &mut World) -> Result<Bridge, String> {
        let &[gap_start, gap_end] = entity.nodes.as_slice() else {
            return Err("the bridge needs two nodes, for its gap".into());
        };
        let (left, at) = (room.bounds.x as f32, place(entity, room));
        // Only the x of each node counts.
        let gap = left + gap_start.x..left + gap_end.x;
        let mut looks = BRIDGE_LOOKS.iter().cycle();
        let mut standing = Vec::new();
        let mut x = at.x;
        // Posts 16 pixels wide are the first and tenth of every eleven pieces.
        for piece in (0..11).cycle() {
            if x >= at.x + entity.width as f32 {
                break;
            }
            let (source_x, width) = match piece {
                0 => (0, 16),
                1 => (16, 8),
                2..8 => {
                    let look = looks.next().expect("a cycle has no end") - b'0';
                    (24 + 8 * i32::from(look), 8)
                }
                8 => (72, 8),
                9 => (80, 16),
                _ => (96, 8),
            };
            if !gap.contains(&x) {
                standing.push(BridgeTile {
                    x,
                    y: at.y,
                    width,
                    source_x,
                    shaking: false,
                    dropped: 0.0,
                    platform: Some(world.add_one_way(x as i32, at.y as i32, width)),
                    timer: 0.0,
                    speed: 0.0,
                });
            }
            x += width as f32;
        }
        if standing.len() < 11 {
            return Err("the bridge is too short to collapse".into());
        }
        Ok(Bridge {
            x: at.x,
            width: entity.width as f32,
            standing,
            falling: Vec::new(),
            collapsing: false,
            near_end: true,
            at_end: true,
            timer: 0.0,
        })
    }

    fn drop_tiles(&mut self, tiles: std::ops::Range<usize>, mut after: impl FnMut() -> f32) {
        let dropped = self.standing.drain(tiles);
        self.falling.extend(dropped.map(|tile| tile.fall(after())));
    }

    /// Drops what the player's progress calls for.
    fn update(&mut self, player: Body, delta: f32, random: &mut Random, actions: &mut Vec<Action>) {
        const RUMBLE: Voice = Voice::BridgeRumble;
        if player.dead {
            actions.push(Action::StopSound(RUMBLE));
            return;
        }
        let count = self.standing.len();
        if !self.collapsing {
            if player.x >= self.x + 112.0 {
                self.collapsing = true;
                actions.push(Action::PlayMusic("event:/music/lvl0/bridge"));
                actions.push(Action::StartSound {
                    voice: RUMBLE,
                    event: "event:/game/00_prologue/bridge_rumble_loop",
                    at: self.standing[0].at(),
                    looped: true,
                });
                self.drop_tiles(0..11, || random.range(0.1, 0.5));
            }
        } else if count == 0 {
            // The last tile has gone.
        } else if self.near_end && player.x > self.x + self.width - 216.0 {
            self.near_end = false;
            // The five to the left of the last seven.
            let range = count.saturating_sub(12)..count.saturating_sub(7);
            self.drop_tiles(range, || random.range(0.1, 0.5));
        } else if self.at_end && player.x > self.x + self.width - 104.0 {
            self.at_end = false;
            self.drop_tiles(count.saturating_sub(7)..count, || random.range(0.1, 0.3));
        } else if self.timer > 0.0 {
            self.timer -= delta;
            // Never leaves more than four tiles behind the player.
            if count >= 5 && player.x >= self.standing[4].x {
                self.drop_tiles(0..1, || 0.2);
            }
        } else {
            self.drop_tiles(0..1, || 0.2);
            self.timer = 0.2;
        }
        if count > 0 && self.standing.is_empty() {
            actions.push(Action::StopSound(RUMBLE));
        }
    }

    fn update_falling(&mut self, world: &mut World, delta: f32, actions: &mut Vec<Action>) {
        for tile in &mut self.falling {
            let post = tile.width == 16;
            if tile.shaking {
                tile.timer -= delta;
                if tile.timer <= 0.0 {
                    tile.shaking = false;
                    if let Some(id) = tile.platform.take() {
                        world.remove(id);
                    }
                    actions.push(shake(0.1));
                    if post {
                        let event = "event:/game/00_prologue/bridge_support_break";
                        actions.push(sound(event, tile.at()));
                    }
                }
                continue;
            }
            tile.dropped += delta;
            let (limit, pull) = if post { (120.0, 600.0) } else { (200.0, 900.0) };
            tile.speed = approach(tile.speed, limit, pull * delta);
            tile.y += tile.speed * delta;
        }
        self.falling.retain(|tile| tile.y <= 220.0);
    }
}

impl BridgeTile {
    fn at(&self) -> Point {
        Point {
            x: self.x,
            y: self.y,
        }
    }
}

/// The rock that falls behind the player in the first room. It is a solid.
#[derive(Clone)]
struct Rock {
    id: PlatformId,
    /// Left and right edges.
    span: (f32, f32),
    from: Point,
    to: Point,
    shaking: bool,
    /// Where the script wants it, from 0 to 1 of the way down.
    fallen: f32,
}

/// Level zoom, as a factor and the point of the 320x180 screen it is about.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zoom {
    pub factor: f32,
    pub focus: Point,
}

impl Default for Zoom {
    fn default() -> Zoom {
        Zoom {
            factor: 1.0,
            focus: Point { x: 160.0, y: 90.0 },
        }
    }
}

/// The words over the last shot.
#[derive(Clone, Debug, PartialEq)]
pub struct EndingText {
    /// Each [`Glyph::fade`](dialog::Glyph::fade) is its opacity.
    pub text: Text,
    /// Height of the text's middle on the 1080 pixel screen. It is centred.
    pub y: f32,
}

/// Opacity of the falling snow, from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Snow {
    /// The map's own `snowfg` and `snowbg`.
    pub level: f32,
    /// The big flakes that the overworld also has.
    pub overworld: f32,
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

/// An entity's position in the world.
fn place(entity: &maps::Entity, room: &Room) -> Point {
    in_world(entity.position, room)
}

fn in_world(point: Point, room: &Room) -> Point {
    Point {
        x: room.bounds.x as f32 + point.x,
        y: room.bounds.y as f32 + point.y,
    }
}

// ---------------------------------------------------------------------------
// The stage
// ---------------------------------------------------------------------------

/// Everything the scripts share.
#[derive(Clone)]
struct Stage {
    texts: Rc<Texts>,
    room: String,
    bounds: maps::Rect,
    input: Input,
    /// Game time this tick covers. [`DELTA`] is its real time.
    delta: f32,
    clock: f32,
    time_rate: f32,
    body: Body,

    granny: Option<Granny>,
    laughter: Vec<Laughter>,
    bird: Option<Bird>,
    sign: Option<Sign>,
    bridge: Option<Bridge>,
    rock: Option<Rock>,

    cutscene: Option<Cutscene>,
    /// The scene whose script starts with the next tick.
    coming: Option<Cutscene>,
    textbox: Option<Textbox>,
    /// The textbox opened this tick, so it starts on the next.
    fresh_textbox: bool,
    zoom: Zoom,
    /// Granny's slow zoom still runs.
    zooming: bool,
    camera_y: Option<f32>,
    music_cued: bool,
    ending_text: Option<EndingText>,
    snow: Snow,
    wipe: Option<ScreenWipe<Action>>,

    random: Random,
    actions: Vec<Action>,
    /// Scripts that start on the next tick.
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

    /// Waits in game time.
    async fn wait(&self, seconds: f32) {
        wait(seconds, || self.get().delta).await;
    }

    /// Waits in real time. Its loop spends its frames differently from
    /// [`wait`], as in the original.
    async fn wait_real(&self, seconds: f32) {
        let mut time = 0.0;
        while time < seconds {
            frame().await;
            time += DELTA;
        }
    }

    fn spawn(&self, script: impl Future<Output = ()> + 'static) {
        self.get().spawned.push(Box::pin(script));
    }

    fn body(&self) -> Body {
        self.get().body
    }

    fn granny(&self, change: impl FnOnce(&mut Granny)) {
        if let Some(granny) = &mut self.get().granny {
            change(granny);
        }
    }

    fn bird<T>(&self, change: impl FnOnce(&mut Bird) -> T) -> T {
        let mut stage = self.get();
        change(stage.bird.as_mut().expect("bird scripts need a bird"))
    }

    fn act(&self, action: Action) {
        self.get().actions.push(action);
    }

    fn sound(&self, event: &'static str, at: Point) {
        self.act(sound(event, at));
    }

    // The player

    /// DummyWalkTo releases the player to friction within four pixels.
    async fn walk_to(&self, x: f32) {
        let offset = || x - self.body().x;
        if offset().abs() <= 4.0 || self.body().dead {
            return;
        }
        let direction = facing(sign(offset()));
        self.act(Action::FacePlayer(direction));
        while offset().abs() > 4.0 && !self.body().wall(sign(offset())) {
            self.act(Action::WalkPlayer(direction));
            frame().await;
        }
        self.act(Action::Coast);
    }

    /// DummyWalkToExact stops at the wall or snaps to a crossed target.
    async fn walk_to_exactly(&self, x: i32) {
        let side = sign(x as f32 - self.body().x);
        if side == 0 {
            return;
        }
        self.act(Action::FacePlayer(facing(side)));
        let snap = loop {
            let body = self.body();
            if body.dead || body.x == x as f32 || body.wall(side) {
                break None;
            }
            if sign(x as f32 - body.x) != side {
                break Some(x);
            }
            self.act(Action::WalkPlayer(facing(side)));
            frame().await;
        };
        self.act(Action::EndWalk(snap));
    }

    // The camera

    async fn zoom_to(&self, to: Zoom, seconds: f32) {
        let from = self.get().zoom;
        let mut progress = 0.0;
        while progress < 1.0 {
            let eased = sine_in_out(progress);
            self.get().zoom = Zoom {
                factor: lerp(from.factor, to.factor, eased),
                focus: Point {
                    x: lerp(from.focus.x, to.focus.x, eased),
                    y: lerp(from.focus.y, to.focus.y, eased),
                },
            };
            frame().await;
            progress += self.get().delta / seconds;
        }
        self.get().zoom = to;
    }

    // Birds

    async fn caw(&self) {
        self.bird(|bird| bird.animation.play(&BIRD_CROAK));
        while self.bird(|bird| bird.animation.frame) < 9 {
            frame().await;
        }
        let at = self.bird(|bird| bird.position);
        self.sound("event:/game/general/bird_squawk", at);
    }

    async fn show_sign(&self, label: String, controls: Vec<Control>, caw: bool) {
        if caw {
            nested(self.caw()).await;
        }
        self.get().sign = Some(Sign {
            label,
            controls,
            scale: 0.0,
            open: true,
            fresh: true,
        });
        while self.sign_scale() < 1.0 {
            frame().await;
        }
    }

    async fn hide_sign(&self) {
        if let Some(sign) = &mut self.get().sign {
            sign.open = false;
        }
        while self.sign_scale() > 0.0 {
            frame().await;
        }
        self.get().sign = None;
    }

    fn sign_scale(&self) -> f32 {
        self.get().sign.as_ref().map_or(0.0, |sign| sign.scale)
    }

    async fn startle_and_fly_away(&self) {
        let flag = format!("bird_fly_away_{}", self.get().room);
        self.act(Action::Effect(Effect::SetFlag(flag)));
        nested(self.startle()).await;
        nested(self.fly_away()).await;
    }

    async fn startle(&self) {
        const SECONDS: f32 = 0.8;
        let at = self.bird(|bird| bird.position);
        self.sound("event:/game/general/bird_startle", at);
        self.bird(|bird| bird.animation.play(&BIRD_JUMP));
        let mut left = SECONDS;
        while left > 0.0 {
            frame().await;
            let delta = self.get().delta;
            left -= delta;
            let eased = cube_out(1.0 - left.max(0.0) / SECONDS);
            let speed = lerp(100.0, 20.0, eased);
            self.bird(|bird| {
                bird.position.x -= speed * bird.facing.sign() as f32 * delta;
                bird.position.y -= speed * delta;
            });
        }
        // The original's tween ends after the routine has looked at it.
        frame().await;
    }

    async fn fly_away(&self) {
        let top = self.get().bounds.y as f32;
        let side = self.bird(|bird| {
            bird.animation.play(&BIRD_FLY);
            bird.facing = opposite(bird.facing);
            bird.facing.sign() as f32
        });
        let mut speed = (side * 20.0, -40.0);
        while self.bird(|bird| bird.position.y) > top {
            let delta = self.get().delta;
            speed.0 += side * 140.0 * delta;
            speed.1 -= 120.0 * delta;
            self.bird(|bird| {
                bird.position.x += speed.0 * delta;
                bird.position.y += speed.1 * delta;
            });
            frame().await;
        }
        self.get().bird = None;
    }
}

fn facing(side: i32) -> Facing {
    if side < 0 {
        Facing::Left
    } else {
        Facing::Right
    }
}

fn opposite(side: Facing) -> Facing {
    facing(-side.sign())
}

// ---------------------------------------------------------------------------
// Scenes
// ---------------------------------------------------------------------------

/// The rock in the first room falls behind a player who passes under it.
async fn fall_behind(stage: Shared) {
    const VOICE: Voice = Voice::RockShake;
    let (left, right, from) = {
        let stage = stage.get();
        let rock = stage.rock.as_ref().expect("this script has a rock");
        (rock.span.0, rock.span.1, rock.from)
    };
    let set_shaking = |shaking| {
        if let Some(rock) = &mut stage.get().rock {
            rock.shaking = shaking;
        }
    };
    loop {
        frame().await;
        let player = stage.body();
        if !player.dead && (left + 30.0..=right + 8.0).contains(&player.x) {
            break;
        }
    }
    stage.act(Action::StartSound {
        voice: VOICE,
        event: "event:/game/00_prologue/fallblock_first_shake",
        at: from,
        looped: true,
    });
    set_shaking(true);
    let mut time = 1.2;
    while time > 0.0 {
        let player = stage.body();
        if !player.dead && !(left + 28.0..right - 8.0).contains(&player.x) {
            break;
        }
        frame().await;
        time -= stage.get().delta;
    }
    set_shaking(false);
    stage.act(Action::SetSoundParameter {
        voice: VOICE,
        name: "release",
        value: 1.0,
    });
    let mut fallen = 0.0;
    while fallen < 1.0 {
        frame().await;
        fallen = approach(fallen, 1.0, 2.0 * stage.get().delta);
        if let Some(rock) = &mut stage.get().rock {
            rock.fallen = fallen * fallen * fallen;
        }
    }
    let to = stage.get().rock.as_ref().map_or(from, |rock| rock.to);
    stage.act(Action::StopSound(VOICE));
    stage.sound("event:/game/00_prologue/fallblock_first_impact", to);
    stage.act(shake(0.3));
    set_shaking(true);
    stage.wait(0.25).await;
    set_shaking(false);
}

/// The first bird teaches climbing, until the player is up beside it.
async fn teach_climbing(stage: Shared) {
    stage.wait(0.25).await;
    let bird = stage.bird(|bird| bird.position);
    let texts = stage.get().texts.clone();
    while (stage.body().x - bird.x).abs() > 120.0 {
        frame().await;
    }
    let mut first = true;
    loop {
        let hold = vec![Control::Text(texts.hold.clone()), Control::Grab];
        nested(stage.show_sign(texts.climb.clone(), hold, first)).await;
        first = false;
        while !stage.body().climbing && stage.body().y > bird.y {
            frame().await;
        }
        if stage.body().y > bird.y {
            stage.sound("event:/ui/game/tutorial_note_flip_back", bird);
            nested(stage.hide_sign()).await;
            let up = vec![
                Control::Grab,
                Control::Text("+".into()),
                Control::Direction(0, -1),
            ];
            nested(stage.show_sign(texts.climb.clone(), up, false)).await;
        }
        while !stage.body().dead && (!stage.body().on_ground || stage.body().climbing) {
            frame().await;
        }
        let done = stage.body().y <= bird.y + 4.0;
        if !done {
            stage.sound("event:/ui/game/tutorial_note_flip_front", bird);
        }
        nested(stage.hide_sign()).await;
        if done {
            break;
        }
    }
    nested(stage.startle_and_fly_away()).await;
}

const GRANNY_EVENTS: usize = 7;

async fn meet_granny(stage: Shared) {
    let Some(granny_x) = stage.get().granny.as_ref().map(|granny| granny.position.x) else {
        return;
    };
    stage.act(Action::StartDummy);
    if (stage.body().x - granny_x).abs() < 20.0 {
        nested(stage.walk_to(granny_x - 48.0)).await;
    }
    stage.act(Action::FacePlayer(Facing::Right));
    stage.wait(0.5).await;
    nested(async {
        {
            let mut stage = stage.get();
            stage.textbox = Some(Textbox::new(stage.texts.granny.clone()));
            stage.fresh_textbox = true;
        }
        while stage.get().textbox.as_ref().is_some_and(Textbox::is_open) {
            frame().await;
        }
    })
    .await;
    // Only the factor eases back. The focus stays until the zoom is reset.
    let focus = stage.get().zoom.focus;
    nested(stage.zoom_to(Zoom { factor: 1.0, focus }, 0.5)).await;
    end_granny(&stage);
}

/// What the `{trigger}` numbers in `CH0_GRANNY` stand for.
async fn granny_event(stage: Shared, index: usize) {
    let Some(granny_x) = stage.get().granny.as_ref().map(|granny| granny.position.x) else {
        return;
    };
    let close_up = |y, factor| Zoom {
        factor,
        focus: Point { x: 210.0, y },
    };
    let play = |clip| stage.granny(|granny| granny.animation.play(clip));
    match index {
        // They meet.
        0 => {
            stage.wait(0.25).await;
            let player_x = stage.body().x;
            stage.granny(|granny| granny.mirrored = player_x < granny.position.x);
            nested(stage.walk_to(granny_x - 20.0)).await;
            stage.act(Action::FacePlayer(Facing::Right));
            stage.wait(0.8).await;
        }
        // The player runs along.
        1 => {
            nested(stage.walk_to_exactly(granny_x as i32 + 48)).await;
            stage.wait(0.8).await;
            stage.act(Action::FacePlayer(Facing::Left));
            stage.wait(0.4).await;
            stage.granny(|granny| granny.mirrored = false);
            // The focus jumps, which does not show while nothing is zoomed.
            stage.get().zoom.focus = close_up(90.0, 2.0).focus;
            nested(stage.zoom_to(close_up(90.0, 2.0), 0.5)).await;
            stage.wait(0.2).await;
        }
        // Granny laughs, and makes air quotes.
        2 => {
            stage.wait(0.6).await;
            stage.granny(|granny| granny.first_laugh = true);
            play(&GRANNY_LAUGH);
            stage.wait(2.0).await;
            play(&AIR_QUOTES);
        }
        3 => {
            stage.granny(|granny| granny.first_laugh = false);
            frame().await;
            play(&GRANNY_LAUGH);
        }
        4 => play(&GRANNY_IDLE),
        // A slow, ominous zoom, which the talk goes on over.
        5 => {
            stage.get().zooming = true;
            let zoom = stage.clone();
            stage.spawn(async move {
                zoom.zoom_to(close_up(100.0, 4.0), 3.0).await;
                zoom.get().zooming = false;
            });
            play(&GRANNY_IDLE);
            stage.wait(0.2).await;
        }
        // Back to the player.
        6 => {
            while stage.get().zooming {
                frame().await;
            }
            stage.wait(0.2).await;
            nested(stage.zoom_to(close_up(90.0, 2.0), 0.5)).await;
            stage.wait(0.2).await;
        }
        _ => {}
    }
}

/// Leaves everything as the talk does. Skipping it comes here too.
fn end_granny(stage: &Shared) {
    let stage = &mut *stage.get();
    let granny = stage.granny.as_mut().expect("Granny started this scene");
    granny.animation.play(&GRANNY_LAUGH);
    granny.mirrored = false;
    stage.actions.push(Action::LeaveGranny(granny.position.x as i32 + 48));
    stage.textbox = None;
    stage.zoom = Zoom::default();
    stage.cutscene = None;
    stage.actions.push(Action::Effect(Effect::SetFlag(GRANNY_FLAG.into())));
}

/// The second bird waits above the screen for a player about to fall short.
async fn await_leap(stage: Shared) {
    let home = stage.bird(|bird| bird.home);
    let top = stage.get().bounds.y as f32;
    stage.bird(|bird| {
        bird.position = Point {
            x: home.x + 32.0,
            y: top,
        }
    });
    stage.wait(1.0).await;
    loop {
        let player = stage.body();
        // Both ends are left out of each height.
        let within = |x: f32, top: f32, bottom: f32| {
            player.x > home.x - x && player.y > home.y + top && player.y < home.y + bottom
        };
        let invincible = stage.get().input.invincible;
        if !player.dead && (within(92.0, -20.0, -10.0) || invincible && within(60.0, 0.0, 34.0)) {
            break;
        }
        frame().await;
    }
    stage.get().coming = Some(Cutscene::Ending);
    stage.spawn(ending(stage.clone()));
}

/// Time stops, the bird teaches the dash, and the chapter ends.
async fn ending(stage: Shared) {
    stage.get().cutscene = Some(Cutscene::Ending);
    while stage.get().time_rate > 0.0 {
        frame().await;
        if stage.get().time_rate < 0.5 {
            stage.act(Action::StopSound(Voice::BridgeRumble));
        }
        stage.act(Action::StopShake);
        stage.get().time_rate -= DELTA * 2.0;
    }
    stage.get().time_rate = 0.0;
    stage.act(Action::StartDummy);
    stage.act(Action::FacePlayer(Facing::Right));
    nested(stage.wait_real(1.0)).await;

    fly_in(&stage).await;
    nested(stage.wait_real(0.5)).await;
    stage.bird(|bird| bird.animation.play(&BIRD_PECK));
    nested(stage.wait_real(1.1)).await;
    let label = stage.get().texts.dash.clone();
    let controls = vec![
        Control::Direction(1, -1),
        Control::Text("+".into()),
        Control::Dash,
    ];
    nested(stage.show_sign(label, controls, true)).await;
    loop {
        let Input { aim, dash, .. } = stage.get().input;
        if aim.x > 0.0 && aim.y < 0.0 && dash {
            break;
        }
        frame().await;
    }

    let (x, y) = (stage.body().x, stage.body().y);
    let chest = Point { x, y: y - 5.5 };
    stage.sound("event:/char/madeline/dash_red_right", chest);
    stage.act(Action::LearnDash);
    stage.get().time_rate = 1.0;
    stage.get().music_cued = true;
    stage.act(Action::CueMusic);
    let hiding = stage.clone();
    stage.spawn(async move { hiding.hide_sign().await });
    stage.wait(0.25).await;
    let flying = stage.clone();
    stage.spawn(async move { flying.startle_and_fly_away().await });
    while !stage.body().dead && !stage.body().on_ground {
        frame().await;
    }
    stage.wait(2.0).await;
    stage.act(Action::PlayMusic("event:/music/lvl0/title_ping"));
    stage.wait(2.0).await;

    show_ending_text(&stage, false);
    let revealing = stage.clone();
    stage.spawn(async move {
        revealing.wait(4.0).await;
        reveal_ending_text(&revealing).await;
    });
    let top = stage.get().bounds.y as f32;
    let mut progress = 0.0;
    while progress < 1.0 {
        {
            let mut stage = stage.get();
            let delta = stage.delta;
            progress += delta * 0.25;
            // The final increment can take the easing curve just past one.
            let eased = crate::runtime::ease::cube_in_out(progress);
            stage.snow.level = approach(stage.snow.level, 0.0, delta * 0.5);
            stage.snow.overworld = approach(stage.snow.overworld, 1.0, delta * 0.5);
            stage.camera_y = Some((f64::from(top) - f64::from(ENDING_RISE) * f64::from(eased)) as f32);
            if let Some(ending) = &mut stage.ending_text {
                ending.y = HUD.1 / 2.0 - HUD.1 * (1.0 - eased);
            }
        }
        frame().await;
    }
    end_ending(&stage);
}

/// The bird falls in from above and opens its wings halfway. Not a nested
/// routine in the original, so it costs no frames of its own.
async fn fly_in(stage: &Shared) {
    const VOICE: Voice = Voice::BirdFlight;
    let (from, to) = stage.bird(|bird| {
        bird.facing = Facing::Left;
        bird.animation.play(&BIRD_FALL);
        (bird.position, bird.home)
    });
    stage.act(Action::StartSound {
        voice: VOICE,
        event: "event:/game/general/bird_in",
        at: from,
        looped: false,
    });
    let mut progress: f32 = 0.0;
    while progress < 1.0 {
        let eased = 1.0 - (1.0 - progress).powi(2);
        let at = Point {
            x: lerp(from.x, to.x, eased),
            y: lerp(from.y, to.y, eased),
        };
        stage.bird(|bird| {
            bird.position = at;
            if progress > 0.5 {
                bird.animation.play(&BIRD_FLY);
            }
        });
        stage.act(Action::MoveSound { voice: VOICE, at });
        progress += DELTA * 0.5;
        frame().await;
    }
    stage.bird(|bird| {
        bird.position = to;
        bird.animation.play(&BIRD_IDLE);
    });
    stage.sound("event:/game/general/bird_land_dirt", to);
}

fn show_ending_text(stage: &Shared, in_place: bool) {
    let mut stage = stage.get();
    let text = stage.texts.ending.clone();
    let y = if in_place { HUD.1 / 2.0 } else { -HUD.1 / 2.0 };
    stage.ending_text = Some(EndingText { text, y });
}

/// Fades in one letter after another, twenty a second.
async fn reveal_ending_text(stage: &Shared) {
    let count = stage.get().texts.ending.nodes.len();
    for index in 0..count {
        loop {
            {
                let mut stage = stage.get();
                let step = stage.delta * 20.0;
                let node = stage.ending_text.as_mut().map(|e| &mut e.text.nodes[index]);
                let Some(Node::Glyph(glyph)) = node else {
                    break;
                };
                glyph.fade = (glyph.fade + step).min(1.0);
                if glyph.fade == 1.0 {
                    break;
                }
            }
            frame().await;
        }
    }
}

/// Holds the last shot for three seconds, then leaves the chapter.
fn end_ending(stage: &Shared) {
    {
        let mut stage = stage.get();
        stage.cutscene = None;
        stage.time_rate = 1.0;
    }
    let leaving = stage.clone();
    stage.spawn(async move {
        leaving.wait(3.0).await;
        leaving.act(Action::CompleteArea);
        leaving.get().wipe = Some(ScreenWipe::fade(Action::LeaveChapter));
    });
}

/// Runs alone: nothing else moves until it ends.
async fn skip(stage: Shared, cutscene: Cutscene) {
    let wait = || poll_fn(|_| stage.get().wipe.as_ref().unwrap().wait());
    stage.get().wipe = Some(ScreenWipe::skip_out());
    nested(wait()).await;
    match cutscene {
        Cutscene::Granny => {
            end_granny(&stage);
            stage.get().wipe = Some(ScreenWipe::skip_in());
            nested(wait()).await;
        }
        Cutscene::Ending => {
            skip_ending(&stage);
            end_ending(&stage);
        }
    }
    stage.get().wipe = None;
}

fn skip_ending(stage: &Shared) {
    stage.act(Action::SkipEnding(ENDING_SPOT));
    show_ending_text(stage, true);
    let revealing = stage.clone();
    stage.spawn(async move { reveal_ending_text(&revealing).await });
    let mut stage = stage.get();
    stage.bird = None;
    stage.sign = None;
    if !std::mem::replace(&mut stage.music_cued, true) {
        stage.actions.push(Action::CueMusic);
    }
    stage.snow = Snow {
        level: 0.0,
        overworld: 1.0,
    };
    stage.camera_y = Some(stage.bounds.y as f32 - ENDING_RISE);
}

/// Whoever draws the textbox's portraits. The text waits for their begin
/// animations. Each method does what its namesake in [`Host`] says.
pub trait Portraits {
    fn has_portrait(&self, portrait: &Portrait) -> bool;
    /// `restart` means that the sprite or the animation changed.
    fn show_portrait(&mut self, portrait: &Portrait, restart: bool) -> bool;
    fn begin_animation_playing(&self) -> bool;
    fn animate_portrait(&mut self, delta: f32);
}

/// The textbox's view of the scene that talks through it.
struct Talk<'a> {
    stage: &'a Shared,
    event: &'a mut Option<Script>,
    portraits: &'a mut dyn Portraits,
}

impl Host for Talk<'_> {
    fn continue_pressed(&self) -> bool {
        self.stage.get().input.confirm
    }

    fn trigger_count(&self) -> usize {
        GRANNY_EVENTS
    }

    fn step_trigger(&mut self, index: usize) -> bool {
        let start = || -> Script { Box::pin(granny_event(self.stage.clone(), index)) };
        let done = resume(self.event.get_or_insert_with(start));
        if done {
            *self.event = None;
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

pub struct Prologue {
    stage: Shared,
    scripts: Vec<Script>,
    /// The `{trigger}` that the textbox waits for.
    event: Option<Script>,
    skip: Option<Script>,
}

impl Prologue {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        let stage = &mut *self.stage.get();
        tour.all("prologue granny", stage.granny.iter_mut().map(|it| &mut it.position));
        tour.all("prologue bird", stage.bird.iter_mut().map(|it| &mut it.position));
    }

    /// A copy with a stage of its own. Scripts do not come along: see
    /// [`crate::runtime::copy_whole`].
    pub(crate) fn copy(&self) -> Prologue {
        Prologue {
            stage: self.stage.copy(),
            scripts: self.scripts.clone(),
            event: self.event.clone(),
            skip: self.skip.clone(),
        }
    }

    /// Sets up a room of `0-Intro`. `session` must already count the room as
    /// visited. Adds the rock and the bridge to `world`, so call this before
    /// listing the room's platforms.
    ///
    /// Fails if a map gives an entity too few nodes.
    pub fn load(
        room: &Room,
        session: &Session,
        world: &mut World,
        texts: Rc<Texts>,
    ) -> Result<Prologue, String> {
        let stage = Shared(Rc::new(RefCell::new(Stage {
            texts,
            room: room.name.clone(),
            bounds: room.bounds,
            input: Input::default(),
            delta: DELTA,
            clock: 0.0,
            time_rate: 1.0,
            body: Body {
                x: 0.0,
                y: 0.0,
                on_ground: false,
                wall_left: false,
                wall_right: false,
                climbing: false,
                dead: false,
            },
            granny: None,
            laughter: Vec::new(),
            bird: None,
            sign: None,
            bridge: None,
            rock: None,
            cutscene: None,
            coming: None,
            textbox: None,
            fresh_textbox: false,
            zoom: Zoom::default(),
            zooming: false,
            camera_y: None,
            music_cued: false,
            ending_text: None,
            snow: Snow {
                level: 1.0,
                overworld: 0.0,
            },
            wipe: None,
            random: Random(0x9E37_79B9),
            actions: Vec::new(),
            spawned: Vec::new(),
        })));

        let visited = |room: &str| session.level_flags.contains(room);
        for entity in &room.entities {
            let at = place(entity, room);
            let kind = |key| entity.attributes.text(key).unwrap_or_default();
            match entity.name.as_str() {
                "introCrusher" => {
                    let node = entity.nodes.first().ok_or("the rock needs a node")?;
                    let to = in_world(*node, room);
                    let done = visited("1") || visited("0b");
                    let start = if done { to } else { at };
                    let (x, y) = (start.x as i32, start.y as i32);
                    let rock = world.add_solid(Rect::new(x, y, entity.width, entity.height));
                    world.set_surface_sound(rock, 4);
                    stage.get().rock = Some(Rock {
                        id: rock,
                        span: (at.x, at.x + entity.width as f32),
                        from: at,
                        to,
                        shaking: false,
                        fallen: if done { 1.0 } else { 0.0 },
                    });
                    if !done {
                        stage.spawn(fall_behind(stage.clone()));
                    }
                }
                "bird" => {
                    let lesson: Script = match &*kind("mode") {
                        // Once the player has been in the next room, it is gone.
                        "ClimbingTutorial" if visited("2") => continue,
                        "ClimbingTutorial" => Box::pin(teach_climbing(stage.clone())),
                        "DashingTutorial" => Box::pin(await_leap(stage.clone())),
                        _ => continue,
                    };
                    let mut stage = stage.get();
                    stage.bird = Some(Bird {
                        position: at,
                        home: at,
                        facing: Facing::Left,
                        animation: Animation::new(&BIRD_IDLE),
                    });
                    stage.spawned.push(lesson);
                }
                "npc" if kind("npc") == "granny_00_house" => {
                    let done = session.flag(GRANNY_FLAG);
                    let clip = if done { &GRANNY_LAUGH } else { &GRANNY_IDLE };
                    let mut stage = stage.get();
                    stage.granny = Some(Granny {
                        position: at,
                        mirrored: false,
                        animation: Animation::new(clip),
                        first_laugh: false,
                        laugh_ready: true,
                        meeting: if done { Meeting::Started } else { Meeting::Waiting },
                    });
                    stage.laughter.push(Laughter {
                        origin: Point {
                            x: at.x + 8.0,
                            y: at.y - 4.0,
                        },
                        ..Laughter::default()
                    });
                }
                // The laughter that follows the player onto the bridge.
                "hahaha" => {
                    let from = entity.nodes.first().map(|node| in_world(*node, room));
                    let audible = entity.attributes.bool("triggerLaughSfx") == Some(true);
                    let flag = kind("ifset");
                    let mut stage = stage.get();
                    stage.laughter.push(Laughter {
                        origin: at,
                        sound_from: from.filter(|_| audible),
                        enabled: !flag.is_empty() && session.flag(&flag),
                        ..Laughter::default()
                    });
                }
                "bridge" => stage.get().bridge = Some(Bridge::load(entity, room, world)?),
                _ => {}
            }
        }

        Ok(Prologue {
            stage,
            scripts: Vec::new(),
            event: None,
            skip: None,
        })
    }

    /// NPC00_Granny has depth 1000, ahead of the player. A queued cutscene
    /// starts on the next update, then its coroutine runs after the player.
    pub(crate) fn before_player(&self, player: &Player, world: &impl crate::player::World) {
        if player.state() == State::Dead || self.start_meeting() {
            return;
        }
        let stage = &mut *self.stage.get();
        let Some(granny) = &mut stage.granny else {
            return;
        };
        if granny.meeting == Meeting::Started {
            return;
        }
        let at = player.place();
        let position = granny.position;
        if (stage.bounds.x as f32 + 96.0..=position.x + 16.0).contains(&at.x)
            && (at.y - position.y).abs() < 4.0
            && player.facing.sign() == sign(position.x - at.x)
            && player.touches_ground(world)
        {
            granny.meeting = Meeting::Queued;
        }
    }

    /// Returns whether a queued meeting with Granny starts now.
    fn start_meeting(&self) -> bool {
        let stage = &mut *self.stage.get();
        let queued = |granny: &&mut Granny| granny.meeting == Meeting::Queued;
        let Some(granny) = stage.granny.as_mut().filter(queued) else {
            return false;
        };
        granny.meeting = Meeting::Started;
        stage.cutscene = Some(Cutscene::Granny);
        stage.spawned.push(Box::pin(meet_granny(self.stage.clone())));
        true
    }

    /// Runs one tick. `world` must hold the platforms that `load` added.
    /// `portraits` hears from the textbox only while one is on screen.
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
            return self.finish_tick();
        }
        {
            let mut stage = self.stage.get();
            stage.input = input;
            stage.delta = DELTA * stage.time_rate;
            stage.clock += stage.delta;
            if player.state() == State::Dead {
                // The level will load the room again. Until then nobody acts.
                stage.cutscene = None;
                stage.textbox = None;
                stage.time_rate = 1.0;
                self.scripts.clear();
                stage.spawned.clear();
            }
        }
        self.see_player(player, world);
        self.update_cast(world);

        self.scripts.append(&mut self.stage.get().spawned);
        self.stage.get().coming = None;
        self.scripts.retain_mut(|script| !resume(script));

        self.move_rock(world);
        self.update_textbox(portraits);
        let mut stage = self.stage.get();
        if let Some(sign) = &mut stage.sign
            && !std::mem::take(&mut sign.fresh)
        {
            let target = if sign.open { 1.0 } else { 0.0 };
            sign.scale = approach(sign.scale, target, DELTA * 8.0);
        }
        drop(stage);
        self.finish_tick()
    }

    fn finish_tick(&self) -> Vec<Action> {
        let stage = &mut *self.stage.get();
        stage.actions.extend(ScreenWipe::update_level(&mut stage.wipe));
        std::mem::take(&mut stage.actions)
    }

    fn see_player(&self, player: &Player, world: &World) {
        let mut stage = self.stage.get();
        let (x, y) = player.position();
        stage.body.x = x as f32;
        stage.body.y = y as f32;
        stage.body.climbing = player.state() == State::Climb;
        stage.body.dead = player.state() == State::Dead;
        let area = player.hitbox();
        stage.body.sense(world, Rect::new(area.x, area.y, area.width, area.height));
    }

    fn update_cast(&self, world: &mut World) {
        let mut borrowed = self.stage.get();
        let stage = &mut *borrowed;
        let (body, delta) = (stage.body, stage.delta);

        let mut laughing = None;
        if let Some(granny) = &mut stage.granny {
            let position = granny.position;
            granny.animation.update(delta, &mut stage.random);
            let laugh = granny.laugh();
            stage
                .actions
                .extend(laugh.map(|event| sound(event, position)));
            laughing = Some(granny.animation.plays(&GRANNY_LAUGH));
        }
        for laughter in &mut stage.laughter {
            // Granny's own follows her animation. The one on the bridge is on
            // or off for good.
            if let Some(laughing) = laughing {
                laughter.enable(laughing);
            }
            if laughter.enabled
                && let Some(from) = laughter.sound_from
                && crate::runtime::calc::scene_interval(stage.clock, delta, 0.4)
            {
                let event = "event:/char/granny/laugh_oneha";
                stage.actions.push(sound(event, from));
            }
            laughter.update(delta);
        }
        if let Some(bridge) = &mut stage.bridge {
            bridge.update(body, delta, &mut stage.random, &mut stage.actions);
            bridge.update_falling(world, delta, &mut stage.actions);
        }
        if let Some(bird) = &mut stage.bird {
            // Birds move in real time, even while the rest stands still.
            let changed = bird.animation.update(DELTA, &mut stage.random);
            let across = bird.position.x - stage.input.camera_x;
            let pecks = changed && bird.animation.plays(&BIRD_PECK) && bird.animation.frame == 6;
            if pecks && across > 64.0 && across < 256.0 {
                let peck = sound("event:/game/general/bird_peck", bird.position);
                stage.actions.push(peck);
            }
        }
    }

    fn move_rock(&self, world: &mut World) {
        let mut borrowed = self.stage.get();
        let stage = &mut *borrowed;
        let Some(rock) = &stage.rock else {
            return;
        };
        let Some(platform) = world.platform(rock.id) else {
            return;
        };
        let from = platform.rect;
        let goal = lerp(rock.from.y, rock.to.y, rock.fallen);
        let amount = goal - (from.y as f32 + platform.remainder[1]);
        if amount == 0.0 || stage.delta == 0.0 {
            return;
        }
        let lift = amount / stage.delta;
        // It carries no `Actor`: the level moves the player itself.
        let crushed = world.move_platform(rock.id, Axis::Y, amount, lift, &mut []);
        debug_assert!(crushed.is_empty());
        let to = world
            .platform(rock.id)
            .map_or(from, |platform| platform.rect);
        if to != from {
            stage.actions.push(Action::Effect(Effect::BlockMoved {
                id: rock.id,
                from,
                to,
                lift_speed: (0.0, lift),
            }));
        }
    }

    fn update_textbox(&mut self, portraits: &mut dyn Portraits) {
        // The events change the stage, so the box leaves it meanwhile.
        let (mut textbox, delta) = {
            let mut stage = self.stage.get();
            if std::mem::take(&mut stage.fresh_textbox) {
                return;
            }
            let Some(textbox) = stage.textbox.take() else {
                self.event = None;
                return;
            };
            (textbox, stage.delta)
        };
        let mut talk = Talk {
            stage: &self.stage,
            event: &mut self.event,
            portraits,
        };
        textbox.update(DELTA, delta, &mut talk);
        self.stage.get().textbox = Some(textbox);
    }

    /// Lets a scene that the last tick asked for begin before the level looks at
    /// the pause button, so that the pause menu offers to skip it. Its script
    /// still starts with the tick.
    pub fn open_scene(&mut self) {
        self.start_meeting();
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
        self.scripts.clear();
        self.event = None;
        let mut stage = self.stage.get();
        stage.spawned.clear();
        stage.textbox = None;
        stage.zooming = false;
        stage.time_rate = 1.0;
        if cutscene == Cutscene::Ending {
            stage.actions.push(Action::StopGameplaySounds);
        }
        self.skip = Some(Box::pin(skip(self.stage.clone(), cutscene)));
        true
    }

    // What the level asks each tick

    pub fn time_rate(&self) -> f32 {
        self.stage.get().time_rate
    }

    pub fn in_cutscene(&self) -> Option<Cutscene> {
        self.stage.get().cutscene
    }

    pub fn skipping(&self) -> bool {
        self.skip.is_some()
    }

    // For drawing. Each borrows the stage, so let go before the next update.

    pub fn zoom(&self) -> Zoom {
        self.stage.get().zoom
    }

    /// Height of the camera's top edge, once the ending has taken it over.
    pub fn camera_y(&self) -> Option<f32> {
        self.stage.get().camera_y
    }

    pub fn snow(&self) -> Snow {
        self.stage.get().snow
    }

    /// Opacity of the black over everything.
    pub fn darkness(&self) -> f32 {
        self.stage.get().wipe.as_ref().map_or(0.0, ScreenWipe::opacity)
    }

    /// The rock and whether it shakes, tileset `3`.
    pub fn rock(&self) -> Option<(PlatformId, bool)> {
        let stage = self.stage.get();
        stage.rock.as_ref().map(|rock| (rock.id, rock.shaking))
    }

    pub fn draw_with<T>(&self, draw: impl FnOnce(Cast<'_>) -> T) -> T {
        let stage = self.stage.get();
        let bridge = stage.bridge.as_ref();
        draw(Cast {
            granny: stage.granny.as_ref(),
            laughter: &stage.laughter,
            bird: stage.bird.as_ref(),
            sign: stage.sign.as_ref(),
            standing: bridge.map_or(&[], |bridge| &bridge.standing),
            falling: bridge.map_or(&[], |bridge| &bridge.falling),
            textbox: stage.textbox.as_ref(),
            ending_text: stage.ending_text.as_ref(),
        })
    }
}

/// What [`Prologue::draw_with`] shows, back to front.
#[derive(Clone, Copy)]
pub struct Cast<'a> {
    pub granny: Option<&'a Granny>,
    pub standing: &'a [BridgeTile],
    pub falling: &'a [BridgeTile],
    pub bird: Option<&'a Bird>,
    pub laughter: &'a [Laughter],
    pub sign: Option<&'a Sign>,
    pub textbox: Option<&'a Textbox>,
    pub ending_text: Option<&'a EndingText>,
}

// ---------------------------------------------------------------------------
// The opening text
// ---------------------------------------------------------------------------

/// What the text screen's pause menu offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VignetteChoice {
    Resume,
    Skip,
    Quit,
}

impl VignetteChoice {
    /// In menu order.
    pub const ALL: [VignetteChoice; 3] = [Self::Resume, Self::Skip, Self::Quit];

    pub fn dialog_key(self) -> &'static str {
        match self {
            Self::Resume => "INTRO_VIGNETTE_RESUME",
            Self::Skip => "INTRO_VIGNETTE_SKIP",
            Self::Quit => "INTRO_VIGNETTE_QUIT",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VignetteAction {
    /// Start [`Vignette::SOUND`]. The level's music waits for the level.
    StartSound,
    PauseSound(bool),
    /// Cut it.
    StopSound,
    /// A menu sound.
    PlaySound(&'static str),
    /// Load the chapter with the regular player walk.
    StartChapter,
    ReturnToMap,
}

/// The lines on black before the chapter. Show it when the Prologue starts from
/// the beginning, but not for a continued save.
#[derive(Clone)]
pub struct Vignette {
    stage: Rc<RefCell<Page>>,
    script: Option<Script>,
    timer: f32,
    paused: bool,
    /// How visible the menu is, from 0 to 1. The text makes way for it.
    menu: f32,
    menu_backdrop: f32,
    leaving: Option<ScreenWipe<VignetteAction>>,
    choice: Option<VignetteChoice>,
    actions: Vec<VignetteAction>,
}

struct Page {
    text: Text,
    /// Index of the page's first node, or the node count after the last page.
    start: usize,
    opacity: f32,
}

impl Vignette {
    pub const SOUND: &'static str = "event:/game/00_prologue/intro_vignette";
    /// Length of [`Vignette::SOUND`], in seconds.
    const LENGTH: f32 = 18.683;

    pub fn new(texts: &Texts) -> Vignette {
        let stage = Rc::new(RefCell::new(Page {
            text: texts.intro.clone(),
            start: 0,
            opacity: 0.0,
        }));
        Vignette {
            script: Some(Box::pin(show_pages(stage.clone()))),
            stage,
            timer: 0.0,
            paused: false,
            menu: 0.0,
            menu_backdrop: 0.0,
            leaving: None,
            choice: None,
            actions: vec![VignetteAction::StartSound],
        }
    }

    /// Runs one tick. `pause` is true on the tick that pause goes down. While
    /// [`Vignette::paused`], show the menu and pass its result to
    /// [`Vignette::choose`].
    pub fn update(&mut self, pause: bool) -> Vec<VignetteAction> {
        if let Some(choice) = self.choice.take() {
            self.apply_choice(choice);
        } else if self.leaving.is_none() && !self.paused {
            if self.script.as_mut().is_some_and(resume) {
                self.script = None;
            }
            self.timer += DELTA;
            if self.timer >= Self::LENGTH {
                self.leave(VignetteAction::StartChapter);
            } else if pause && self.timer < Self::LENGTH - 2.0 {
                self.paused = true;
                self.actions
                    .push(VignetteAction::PlaySound("event:/ui/game/pause"));
                self.actions.push(VignetteAction::PauseSound(true));
            }
        }
        if let Some(wipe) = &mut self.leaving {
            self.actions.extend(wipe.update());
            let mut page = self.stage.borrow_mut();
            page.opacity = page.opacity.min(1.0 - wipe.percent);
        }
        let shown = if self.paused { 1.0 } else { 0.0 };
        self.menu = approach(self.menu, shown, DELTA * 8.0);
        self.menu_backdrop = approach(self.menu_backdrop, shown * 0.6, DELTA * 3.0);
        std::mem::take(&mut self.actions)
    }

    /// Answers the menu. Cancel means [`VignetteChoice::Resume`]. Its actions
    /// come with the next update.
    pub fn choose(&mut self, choice: VignetteChoice) {
        if self.paused {
            self.choice = Some(choice);
        }
    }

    fn apply_choice(&mut self, choice: VignetteChoice) {
        self.paused = false;
        match choice {
            VignetteChoice::Resume => {
                self.actions
                    .push(VignetteAction::PlaySound("event:/ui/game/unpause"));
                self.actions.push(VignetteAction::PauseSound(false));
            }
            VignetteChoice::Skip => self.leave(VignetteAction::StartChapter),
            VignetteChoice::Quit => self.leave(VignetteAction::ReturnToMap),
        }
    }

    fn leave(&mut self, then: VignetteAction) {
        self.script = None;
        self.actions.push(VignetteAction::StopSound);
        self.leaving = Some(ScreenWipe::fade(then));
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
        self.leaving.as_ref().map_or(0.0, ScreenWipe::opacity)
    }

    /// Passes `draw` the page's nodes, to centre on the screen, and an opacity
    /// to multiply each glyph's fade by. Does nothing between pages.
    pub fn draw_with(&self, draw: impl FnOnce(&[Node], f32)) {
        let page = self.stage.borrow();
        let opacity = page.opacity * (1.0 - self.menu);
        let nodes = &page.text.nodes[page.start..page.text.next_page_start(page.start)];
        if opacity > 0.0 && !nodes.is_empty() {
            draw(nodes, opacity);
        }
    }
}

/// Fades each page in letter by letter over a second, holds it and fades it.
async fn show_pages(stage: Rc<RefCell<Page>>) {
    wait(3.0, || DELTA).await;
    loop {
        let (start, next, end) = {
            let mut page = stage.borrow_mut();
            page.opacity = 1.0;
            let next = page.text.next_page_start(page.start);
            (page.start, next, page.text.nodes.len())
        };
        let is_glyph = |node: &Node| matches!(node, Node::Glyph(_));
        let glyphs = {
            let page = stage.borrow();
            let nodes = page.text.nodes[start..next].iter();
            nodes.filter(|node| is_glyph(node)).count()
        };
        for index in start..next {
            loop {
                {
                    let page = &mut *stage.borrow_mut();
                    let Node::Glyph(glyph) = &mut page.text.nodes[index] else {
                        break;
                    };
                    glyph.fade = (glyph.fade + DELTA * glyphs as f32).min(1.0);
                    if glyph.fade == 1.0 {
                        break;
                    }
                }
                frame().await;
            }
        }
        wait(2.5, || DELTA).await;
        while stage.borrow().opacity > 0.0 {
            {
                let mut page = stage.borrow_mut();
                page.opacity = (page.opacity - DELTA).max(0.0);
            }
            frame().await;
        }
        stage.borrow_mut().start = next;
        wait(0.5, || DELTA).await;
        if next >= end {
            return;
        }
    }
}
/// Only installed on entering the room left of the bridge. The listener has
/// no timeout and checks the suffix after all presses on the tick.
#[derive(Clone, Default)]
pub(crate) struct Unlock {
    recent: [u8; 10],
    stick: [bool; 4],
    fade: Option<f32>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum UnlockStep {
    Play,
    Flash,
    Frozen,
    GiveUp,
}

impl Unlock {
    pub(crate) fn for_room(area: usize, room: &str, enabled: bool) -> Option<Self> {
        (area == 0 && room == "-1" && !enabled).then(Self::default)
    }

    pub(crate) fn update(&mut self, input: &crate::runtime::Input) -> UnlockStep {
        use crate::runtime::Button::*;
        if let Some(time) = &mut self.fade {
            *time += DELTA;
            return if *time >= 2.0 {
                UnlockStep::GiveUp
            } else {
                UnlockStep::Frozen
            };
        }
        let pressed = input.pressed;
        let (x, y) = input.stick_position();
        for (i, (key, axis, letter)) in [
            (MenuUp, -y, b'u'),
            (MenuDown, y, b'd'),
            (MenuRight, x, b'r'),
            (MenuLeft, -x, b'l'),
        ]
        .into_iter()
        .enumerate()
        {
            let down = axis >= 0.4;
            if pressed.has(key) || (down && !self.stick[i]) {
                self.push(letter);
            }
            self.stick[i] = down;
        }
        if pressed.has(Confirm) {
            self.push(b'A');
        }
        if pressed.has(Journal) {
            self.push(b'L');
        } else if pressed.has(Grab) {
            self.push(b'R');
        }
        if &self.recent == b"lrLRuudlRA" {
            self.fade = Some(0.0);
            UnlockStep::Flash
        } else {
            UnlockStep::Play
        }
    }

    fn push(&mut self, letter: u8) {
        self.recent.rotate_left(1);
        self.recent[9] = letter;
    }

    pub(crate) fn darkness(&self) -> f32 {
        self.fade.map_or(0.0, |time| {
            crate::runtime::ease::cube_out((time / 2.0).min(1.0))
        })
    }
}

#[cfg(test)]
mod unlock_tests {
    use super::*;
    use crate::runtime::{Button::*, Input};

    #[test]
    fn only_the_prologue_minus_one_listener_accepts_the_unlock_sequence() {
        assert!(Unlock::for_room(0, "0", false).is_none());
        assert!(Unlock::for_room(1, "-1", false).is_none());
        assert!(Unlock::for_room(0, "-1", true).is_none());
        let mut listener = Unlock::for_room(0, "-1", false).unwrap();
        for button in [
            MenuUp, MenuLeft, MenuRight, Journal, Grab, MenuUp, MenuUp, MenuDown, MenuLeft, Grab,
        ] {
            let mut input = Input::default();
            input.pressed.insert(button);
            if button == Journal {
                input.pressed.insert(Grab);
            }
            assert_eq!(listener.update(&input), UnlockStep::Play);
        }
        let mut confirm = Input::default();
        confirm.pressed.insert(Confirm);
        assert_eq!(listener.update(&confirm), UnlockStep::Flash);
        for _ in 0..119 {
            assert_eq!(listener.update(&confirm), UnlockStep::Frozen);
        }
        assert_eq!(listener.update(&confirm), UnlockStep::GiveUp);
        assert_eq!(listener.darkness(), 1.0);
    }
}
