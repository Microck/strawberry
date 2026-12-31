//! Crystal hearts, the puzzles that hide Forsaken City's and Reflection's, the
//! cassette, and the cassette blocks with the beat that switches them, as in
//! Celeste 1.4.
//!
//! [`Collectibles`] owns one room's worth. The blocks' platforms live in the
//! shared [`solids::World`]. Loading takes two calls, because spikes and springs
//! must find a block before the beat first lowers it:
//!
//! ```ignore
//! let mut collectibles = Collectibles::load(room, &save, &mut world, beat, entry);
//! // ... load everything that can be fixed to a platform ...
//! let effects = collectibles.begin(&mut world, &player, &save);
//! ```
//!
//! Each tick, after [`crate::player::PlayerInput::update`], build a [`Stage`]
//! with `delta` set to [`DELTA`] times [`Collectibles::time_rate`]. Then:
//!
//! 1. if a freeze is running, count it down and stop here;
//! 2. if [`Collectibles::is_frozen`], call [`Collectibles::update_frozen`] and
//!    nothing else in the level;
//! 3. call [`Collectibles::before_player`];
//! 4. update the player as [`Collectibles::control`] says;
//! 5. call [`Collectibles::touch`], then [`Collectibles::update`].
//!
//! Pass every [`crate::player::Event::Dashed`] on to
//! [`Collectibles::player_dashed`] as it comes, before the view moves. Both
//! puzzles are codes of dashes.
//!
//! While [`Collectibles::time_rate`] is 0.25 or less, a dash does not pause the
//! game, so leave out that [`crate::player::Event::Freeze`].
//!
//! Do nothing here during a room transition: the beat waits for it to end.
//! Take the beat along with [`Collectibles::leave`], after a death too.
//!
//! Hearts and the cassette write to the session and the save themselves. What
//! is left for the caller comes back as [`Effect`]s, to be applied in order.
//!
//! Not ported: particles, light and bloom (the orbs of the statue are here), rumble, achievements, and blocks
//! lifting or being held up by Theo's crystal. No map has the unused
//! `dreamHeartGem`.

use std::f32::consts::PI;

use crate::motion::Tour;
use crate::maps::{self, Point, Room};
use crate::player::{self, DELTA, Player, PlayerInput, SolidId, State, Vec2, vec2};
use crate::save::{AreaKey, AreaMode, CHAPTERS, SaveData, Session};
use crate::solids::{self, Axis, PlatformId, Rect};
use crate::triggers::Triggers;

/// Every map entity name that [`Collectibles::load`] understands.
pub const HANDLED: [&str; 5] = [SATELLITE, STATUE, "blackGem", "cassette", "cassetteBlock"];

const SATELLITE: &str = "birdForsakenCityGem";
const STATUE: &str = "reflectionHeartStatue";
/// Set once the satellite's code has been entered.
const SATELLITE_FLAG: &str = "unlocked_satellite";
/// Each is set once the code of that torch at the statue has been entered.
const TORCH_FLAGS: [&str; 4] = [
    "heartTorch_0",
    "heartTorch_1",
    "heartTorch_2",
    "heartTorch_3",
];

/// Set once the Farewell heart has shown itself to be a fake.
const FAKE_HEART_FLAG: &str = "fake_heart";
const CORE: usize = 9;
const FAREWELL: usize = 10;

/// A sixteenth note at normal tempo, in seconds.
const BEAT_TIME: f32 = 1.0 / 6.0;
const BEATS_PER_SWITCH: i32 = 8;
/// The length of the songs, in beats.
const SONG_BEATS: i32 = 256;
/// Beats that tick by before the song starts.
const LEAD_BEATS: i32 = 16;
/// How far Farewell's own music runs ahead of the count.
const FAREWELL_BEAT_OFFSET: i32 = 5;
/// How far a block in its pressed state sits below its solid one.
const PRESSED_DEPTH: i32 = 2;
/// How far a block may lift a player who stands inside it as it turns solid.
const LIFT_REACH: i32 = 4;

const VIEW: Point = Point { x: 320.0, y: 180.0 };
const VIEW_CENTRE: Point = Point { x: 160.0, y: 90.0 };

// ---------------------------------------------------------------------------
// The caller's side
// ---------------------------------------------------------------------------

/// What a tick may read and change.
pub struct Stage<'a> {
    pub world: &'a mut solids::World,
    /// `None` once the body is gone. A dead player counts as gone.
    pub player: Option<&'a mut Player>,
    pub input: &'a PlayerInput,
    pub triggers: &'a mut Triggers,
    pub save: &'a mut SaveData,
    /// Seconds of game time in this tick, which a heart slows down.
    pub delta: f32,
    /// Top left of the view, as of the last [`Effect::Camera`] or since.
    pub camera: Point,
    pub menu: Menu,
}

impl Stage<'_> {
    fn player(&mut self) -> Option<&mut Player> {
        self.player
            .as_deref_mut()
            .filter(|player| player.state() != State::Dead)
    }
}

/// The menu buttons that went down this tick, and the text box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Menu {
    pub confirm: bool,
    pub cancel: bool,
    /// Whether the text box from the last [`Effect::Say`] is still open.
    pub text_open: bool,
}

/// How the player came to be in the room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    /// Placed in it, at a start or a respawn.
    Spawn,
    Transition,
}

/// How to run step 4 of a tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    /// As usual.
    Free,
    /// Update the player as the original's `DummyUpdate` does: a dash ends, no
    /// key but a held jump counts, and they fall and slow down without turning.
    Dummy,
    /// Leave the player alone.
    Paused,
    /// Call [`Collectibles::fly`] instead of [`Player::update`].
    Flight,
}

/// A sound that has to be changed or stopped later. Each plays once at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Voice {
    /// Mutes the room's music under the song.
    MusicMute,
    Song,
    /// The taste of the B-side's music.
    Preview,
    Heart,
    /// The birds around the satellite's heart.
    Birds,
    /// The satellite's computer, once it is solved.
    Static,
}

/// Something for the rest of the game to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Pause the game for this many seconds. If that is more than what is left
    /// of a running pause, set it and call [`Collectibles::freeze`]. Do the
    /// same for every pause that anything else asks for.
    Freeze(f32),
    Shake,
    /// Flash the screen white.
    Flash,
    /// Put the top left of the view here, before its zoom. It moves on from
    /// there as usual, if the player still updates in this tick.
    Camera(Point),
    /// `position` is `None` for sounds that are not in the room.
    Sound {
        event: &'static str,
        position: Option<Point>,
    },
    VoiceStarted {
        voice: Voice,
        event: &'static str,
        position: Option<Point>,
        parameter: Option<(&'static str, f32)>,
    },
    VoiceSet {
        voice: Voice,
        parameter: &'static str,
        value: f32,
    },
    VoiceStopped(Voice),
    /// Set `sixteenth_note` on the music that is playing.
    MusicNote(f32),
    /// Stop music and ambience.
    Silence,
    /// Make this the session's music and play it.
    Music(&'static str),
    /// What is fixed to this block works, or only shows in `color`. It is never
    /// hidden. Spikes take the block's colour; a working spring keeps its own.
    FixturesEnabled {
        platform: PlatformId,
        enabled: bool,
        color: [u8; 3],
    },
    /// Draw ten orbs out of `from`, into `to` or else the player.
    Orbs {
        from: Point,
        to: Option<Point>,
    },
    /// Collect the berries that follow the player.
    CollectFollowers,
    /// Stop the clocks and call [`SaveData::complete_area`].
    AreaCompleted,
    /// Fade to black over this many seconds.
    FadeOut(f32),
    /// Leave for the results screen.
    ChapterFinished,
    /// Call `Hazards::leave_sandwich_lava`.
    LavaLeaves,
    /// Open a text box, and set [`Menu::text_open`] while it is. In
    /// `CH9_KEEP_GOING`, the first trigger waits 0.1 s, walks the player 10
    /// pixels right if a solid is ahead, and waits 0.2 s.
    Say(&'static str),
    /// The first camera target trigger that overlaps this loses its pull until
    /// the room loads again.
    CameraTargetOff(Rect),
}

/// How the view is enlarged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zoom {
    pub scale: f32,
    /// The point on the screen that stays in place.
    pub focus: Point,
}

/// The line of the poem that comes with a heart.
#[derive(Clone, Debug)]
pub struct Poem {
    /// Dialog key, if the side has a line.
    pub text: Option<String>,
    /// Which heart to show: 0 to 2 for the sides, 3 for the fake.
    pub heart: usize,
    pub heart_alpha: f32,
    pub alpha: f32,
    pub text_alpha: f32,
    /// In pixels of a 1920 by 1080 screen.
    pub offset: Point,
    pub shake: f32,
    animation: Animation,
}

impl Poem {
    /// Drawing the same shatter frame twice must not advance gameplay randomness.
    pub(crate) fn jitter(&self) -> Point {
        let mut random = Random(self.shake.to_bits());
        let mut offset = || (random.next() * 2.0 - 1.0) * 16.0 * self.shake;
        Point { x: offset(), y: offset() }
    }

    /// The heart's image in the GUI atlas: a prefix and a frame number.
    pub fn image(&self) -> (&'static str, usize) {
        let path = match self.heart {
            0 => "collectables/heartgem/0/spin",
            1 => "collectables/heartgem/1/spin",
            2 => "collectables/heartgem/2/spin",
            _ => "collectables/heartgem/3/FakeHeart",
        };
        (path, self.animation.frame())
    }
}

/// The notice that the cassette has opened a B-side, `UI_REMIX_UNLOCKED`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Notice {
    /// Before easing.
    pub alpha: f32,
    /// Whether it waits for a button, and shows so.
    pub waiting: bool,
    pub time: f32,
}

/// The bird that crosses the screen after a fake heart, from left to right.
#[derive(Clone, Copy, Debug)]
pub struct Bird {
    pub position: Point,
    animation: Animation,
}

impl Bird {
    /// Its image in the gameplay atlas: a prefix and a frame number.
    pub fn image(&self) -> (&'static str, usize) {
        // The loop starts on its last image.
        ("characters/bird/fly", (self.animation.frame() + 3) % 4)
    }
}

// ---------------------------------------------------------------------------
// Small parts
// ---------------------------------------------------------------------------

// The original's runtime works in double precision between two stores. These
// do too, because single precision ends some waits a tick early or late.

fn add(a: f32, b: f64) -> f32 {
    (f64::from(a) + b) as f32
}

fn product(a: f32, b: f32) -> f64 {
    f64::from(a) * f64::from(b)
}

fn quotient(a: f32, b: f32) -> f64 {
    f64::from(a) / f64::from(b)
}

fn approach(value: f32, target: f32, step: f32) -> f32 {
    if value > target {
        (value - step).max(target)
    } else {
        (value + step).min(target)
    }
}

fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    add(from, (f64::from(to) - f64::from(from)) * f64::from(amount))
}

fn lerp_point(from: Point, to: Point, amount: f32) -> Point {
    Point {
        x: lerp(from.x, to.x, amount),
        y: lerp(from.y, to.y, amount),
    }
}

/// Like [`lerp_point`], but written with vectors in the game, which round after
/// every step.
fn along_line(from: Point, to: Point, amount: f32) -> Point {
    Point {
        x: from.x + (to.x - from.x) * amount,
        y: from.y + (to.y - from.y) * amount,
    }
}

/// `MathHelper.Clamp`. The lower edge wins where the two cross.
fn clamp(value: f32, low: f32, high: f32) -> f32 {
    value.min(high).max(low)
}

fn cube_in(t: f32) -> f32 {
    (product(t, t) * f64::from(t)) as f32
}

fn cube_out(t: f32) -> f32 {
    1.0 - cube_in(1.0 - t)
}

fn cube_in_out(t: f32) -> f32 {
    if t <= 0.5 {
        cube_in(t * 2.0) / 2.0
    } else {
        cube_out(add(-1.0, product(t, 2.0))) / 2.0 + 0.5
    }
}

fn sine_in_out(t: f32) -> f32 {
    let cosine = product(PI, t).cos() as f32;
    (-f64::from(cosine) / 2.0 + 0.5) as f32
}

/// A damped cosine, for things that wobble when touched.
#[derive(Clone, Copy, Debug)]
struct Wiggler {
    increment: f32,
    sine_step: f32,
    starts_at_zero: bool,
    is_active: bool,
    counter: f32,
    sine: f32,
    value: f32,
}

impl Wiggler {
    fn new(duration: f32, frequency: f32) -> Wiggler {
        Wiggler {
            increment: 1.0 / duration,
            sine_step: PI * 2.0 * frequency,
            starts_at_zero: false,
            is_active: false,
            counter: 0.0,
            sine: 0.0,
            value: 0.0,
        }
    }

    fn start(&mut self) {
        self.is_active = true;
        self.counter = 1.0;
        (self.sine, self.value) = if self.starts_at_zero {
            (PI / 2.0, 0.0)
        } else {
            (0.0, 1.0)
        };
    }

    fn update(&mut self, delta: f32) {
        if !self.is_active {
            return;
        }
        self.sine = add(self.sine, product(self.sine_step, delta));
        self.counter = add(self.counter, -product(self.increment, delta));
        if self.counter <= 0.0 {
            self.counter = 0.0;
            self.is_active = false;
        }
        let cosine = f64::from(self.sine).cos() as f32;
        self.value = cosine * self.counter;
    }
}

/// The frames of an animation, how long each lasts, and what follows it.
#[derive(Debug)]
struct Clip {
    /// A still that comes first, for this many frames.
    still: usize,
    /// The first and last of the frames that move, in order.
    frames: (usize, usize),
    /// Whether the still comes last instead.
    still_last: bool,
    delay: f32,
    /// `None` stops on the last frame.
    next: Option<&'static Clip>,
}

impl Clip {
    fn len(&self) -> usize {
        self.still + self.frames.1 - self.frames.0 + 1
    }

    fn frame(&self, index: usize) -> usize {
        if self.still_last {
            let frame = self.frames.0 + index;
            if frame <= self.frames.1 { frame } else { 0 }
        } else {
            index
                .checked_sub(self.still)
                .map_or(0, |index| self.frames.0 + index)
        }
    }
}

static HEART_SPIN: Clip = Clip {
    still: 10,
    frames: (1, 13),
    still_last: false,
    delay: 0.1,
    next: Some(&HEART_SPIN),
};
static POEM_SPIN: Clip = Clip {
    still: 10,
    frames: (1, 10),
    still_last: false,
    delay: 0.08,
    next: Some(&POEM_SPIN),
};
static POEM_BREAK: Clip = Clip {
    still: 0,
    frames: (11, 32),
    still_last: false,
    delay: 0.07,
    next: None,
};
static BIRD_FLY: Clip = Clip {
    still: 0,
    frames: (0, 3),
    still_last: false,
    delay: 0.1,
    next: Some(&BIRD_FLY),
};
static CODE_BIRD_FLY: Clip = Clip {
    still: 0,
    frames: (0, 1),
    still_last: false,
    delay: 0.08,
    next: Some(&CODE_BIRD_FLY),
};
static SCREEN_NOISE: Clip = Clip {
    still: 0,
    frames: (0, 2),
    still_last: false,
    delay: 0.05,
    next: Some(&SCREEN_NOISE),
};
static TORCH_LIT: Clip = Clip {
    still: 0,
    frames: (1, 6),
    still_last: false,
    delay: 0.08,
    next: Some(&TORCH_LIT),
};
static CASSETTE_IDLE: Clip = Clip {
    still: 30,
    frames: (0, 12),
    still_last: true,
    delay: 0.07,
    next: Some(&CASSETTE_PULSE),
};
static CASSETTE_PULSE: Clip = Clip {
    still: 0,
    frames: (13, 18),
    still_last: false,
    delay: 0.04,
    next: Some(&CASSETTE_IDLE),
};
static CASSETTE_SPIN: Clip = Clip {
    still: 0,
    frames: (0, 12),
    still_last: false,
    delay: 0.07,
    next: Some(&CASSETTE_SPIN),
};

#[derive(Clone, Copy, Debug)]
struct Animation {
    clip: &'static Clip,
    index: usize,
    timer: f32,
    rate: f32,
    is_running: bool,
}

impl Animation {
    fn new(clip: &'static Clip) -> Animation {
        Animation {
            clip,
            index: 0,
            timer: 0.0,
            rate: 1.0,
            is_running: true,
        }
    }

    fn frame(&self) -> usize {
        self.clip.frame(self.index)
    }

    /// Returns whether it came to the end of its clip.
    fn update(&mut self, delta: f32) -> bool {
        if !self.is_running {
            return false;
        }
        self.timer = add(self.timer, product(delta, self.rate));
        if self.timer < self.clip.delay {
            return false;
        }
        self.timer -= self.clip.delay;
        self.index += 1;
        if self.index < self.clip.len() {
            return false;
        }
        match self.clip.next {
            Some(next) => (self.clip, self.index) = (next, 0),
            None => {
                self.index -= 1;
                self.is_running = false;
            }
        }
        true
    }
}

/// The platforms as the player sees them while something here acts on them.
/// Only collision matters then.
struct Solids<'a>(&'a solids::World);

impl player::World for Solids<'_> {
    fn bounds(&self) -> player::Rect {
        player::Rect::default()
    }

    fn solid_in(&self, area: player::Rect) -> Option<SolidId> {
        self.0.solid_at(to_solids(area)).map(|_| SolidId(0))
    }

    fn solid(&self, _: SolidId) -> Option<player::Solid> {
        None
    }

    fn jump_throughs_in(&self, area: player::Rect) -> Vec<player::Rect> {
        self.0
            .one_ways_at(to_solids(area))
            .map(|platform| to_player(platform.rect))
            .collect()
    }
}

fn to_point(at: Vec2) -> Point {
    Point { x: at.x, y: at.y }
}

fn to_vector(at: Point) -> Vec2 {
    vec2(at.x, at.y)
}

/// The direction of `at` from zero, which has none itself.
fn unit(at: Vec2) -> Vec2 {
    if at == Vec2::ZERO {
        at
    } else {
        at * (1.0 / at.length())
    }
}

fn to_solids(rect: player::Rect) -> Rect {
    Rect::new(rect.x, rect.y, rect.width, rect.height)
}

/// Every pixel the player is on. A flight stops between pixels.
fn player_area(flight: Option<&Flight>, player: &Player) -> Rect {
    let hitbox = to_solids(player.hitbox());
    let Some(Flight { position, .. }) = flight else {
        return hitbox;
    };
    let (x, y) = player.position();
    let left = position.x + (hitbox.x - x) as f32;
    let top = position.y + (hitbox.y - y) as f32;
    let right = (left + hitbox.width as f32).ceil() as i32;
    let bottom = (top + hitbox.height as f32).ceil() as i32;
    let (left, top) = (left.floor() as i32, top.floor() as i32);
    Rect::new(left, top, right - left, bottom - top)
}

fn to_player(rect: Rect) -> player::Rect {
    player::Rect::new(rect.x, rect.y, rect.width, rect.height)
}

fn add_unseen_wall(world: &mut solids::World, rect: Rect) -> PlatformId {
    let id = world.add_solid(rect);
    world.set_surface_sound(id, 33);
    platform(world, id).collidable = false;
    id
}

fn platform(world: &mut solids::World, id: PlatformId) -> &mut solids::Platform {
    world
        .platform_mut(id)
        .expect("the room's platforms stay until the next room loads")
}

/// The box that touches a heart or a cassette, 16 pixels each way.
fn pickup_area(centre: Point) -> Rect {
    Rect::new(centre.x as i32 - 8, centre.y as i32 - 8, 16, 16)
}

/// Whether the player's hurtbox is on a heart. The satellite's comes to rest
/// between two pixels, and all of its box counts.
fn is_on_heart(centre: Point, hurtbox: Rect) -> bool {
    (hurtbox.x as f32) < centre.x + 8.0
        && hurtbox.right() as f32 > centre.x - 8.0
        && (hurtbox.y as f32) < centre.y + 8.0
        && hurtbox.bottom() as f32 > centre.y - 8.0
}

/// Where the player stands in the update order. The original goes by depth, and
/// updates what is drawn furthest back first.
fn player_depth(player: Option<&Player>, is_in_front: bool) -> i32 {
    match player.map(Player::state) {
        _ if is_in_front => -2_000_000,
        Some(State::Respawn) => -1_000_000,
        Some(State::DreamDash) => -12_000,
        _ => 0,
    }
}

// ---------------------------------------------------------------------------
// The beat
// ---------------------------------------------------------------------------

/// Counts the music and decides which blocks are solid. It outlives rooms for
/// as long as each has blocks, and it outlives deaths.
#[derive(Clone, Debug)]
pub struct Beat {
    /// Blocks with this index are solid.
    index: i32,
    /// How many indices take turns.
    indices: i32,
    timer: f32,
    beat: i32,
    tempo: f32,
    lead: i32,
    /// `None` in Farewell, where the room's own music sets the pace.
    song: Option<&'static str>,
    /// The first tick only fetches the song.
    has_song: bool,
    /// Whether it updates before a player at the same depth, which whoever was
    /// added last does not.
    leads: bool,
}

impl Beat {
    fn new(area: AreaKey, leads: bool) -> Beat {
        let song = song(area.id);
        Beat {
            index: 0,
            indices: 2,
            timer: 0.0,
            beat: 0,
            tempo: 1.0,
            lead: if song.is_some() { LEAD_BEATS } else { 0 },
            song,
            has_song: song.is_none(),
            leads,
        }
    }

    /// The index whose blocks are solid.
    pub fn index(&self) -> i32 {
        self.index
    }

    /// The beat within the song, from 0 to 255, and the seconds since it.
    pub fn position(&self) -> (i32, f32) {
        (self.beat, self.timer)
    }

    /// What `sixteenth_note` is set to on the music.
    pub fn note(&self) -> f32 {
        let offset = if self.song.is_some() {
            0
        } else {
            FAREWELL_BEAT_OFFSET
        };
        ((self.beat + offset) % SONG_BEATS + 1) as f32
    }
}

fn song(area: usize) -> Option<&'static str> {
    Some(match area {
        2 => "event:/music/cassette/02_old_site",
        3 => "event:/music/cassette/03_resort",
        4 => "event:/music/cassette/04_cliffside",
        5 => "event:/music/cassette/05_mirror_temple",
        6 => "event:/music/cassette/06_reflection",
        7 => "event:/music/cassette/07_summit",
        CORE => "event:/music/cassette/09_core",
        FAREWELL => return None,
        _ => "event:/music/cassette/01_forsaken_city",
    })
}

// ---------------------------------------------------------------------------
// Blocks
// ---------------------------------------------------------------------------

/// One 8 by 8 piece of a block, which looks different at an edge or a corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tile {
    /// Pixels from the block's top left.
    pub x: i32,
    pub y: i32,
    /// Its place in the image, in tiles.
    pub column: u32,
    pub row: u32,
}

/// A block that is solid while its index has the beat.
#[derive(Clone, Debug)]
pub struct Block {
    /// The world knows where it is, and whether it is solid.
    pub platform: PlatformId,
    pub index: i32,
    pub tiles: Vec<Tile>,
    /// How far it stands above its pressed state. Its side shows by as much.
    pub height: i32,
    /// Bigger is further back. The player is at 0.
    pub depth: i32,
    /// The bottom centre of its group, from the block's top left. `scale` works
    /// from there.
    pub origin: (i32, i32),
    /// Whether it wants to be solid. It waits for a player in its way.
    is_activated: bool,
    /// Who was given this depth first.
    order: u32,
    /// The index of the group's first block, which updates for all of them.
    leader: usize,
    tempo: f32,
}

impl Block {
    /// The colour of the images, and of fixtures that work.
    pub fn color(&self) -> [u8; 3] {
        match self.index {
            1 => [0xf0, 0x49, 0xbe],
            2 => [0xfc, 0xdc, 0x3a],
            3 => [0x38, 0xe0, 0x4e],
            _ => [0x49, 0xaa, 0xf0],
        }
    }

    /// The colour of the side, and of fixtures that do not work. The side goes
    /// from 8 pixels above the block's bottom edge to `height` below it, one
    /// step behind the images.
    pub fn pressed_color(&self) -> [u8; 3] {
        let [red, green, blue] = self.color();
        let mix = |tint: u8, color: u8| {
            let share = quotient(tint.into(), 255.0) * quotient(color.into(), 255.0);
            (share as f32 * 255.0) as u8
        };
        [mix(0x66, red), mix(0x7d, green), mix(0xa5, blue)]
    }

    /// The gameplay atlas image that `tiles` come from.
    pub fn image(&self, is_solid: bool) -> String {
        if is_solid {
            "objects/cassetteblock/solid".into()
        } else {
            format!(
                "objects/cassetteblock/pressed{:02}",
                self.index.rem_euclid(4)
            )
        }
    }
}

/// Blocks that touch and have the same index. They turn solid together.
#[derive(Clone, Debug)]
struct Group {
    members: Vec<usize>,
    wiggler: Wiggler,
    /// How much of the wobble it shows. Big groups show less.
    softness: (f32, f32),
    scale: (f32, f32),
}

/// Splits the blocks into groups, in the order the original finds them.
fn find_groups(rects: &[Rect], indices: &[i32]) -> Vec<Vec<usize>> {
    fn grow(group: &mut Vec<usize>, from: usize, rects: &[Rect], indices: &[i32]) {
        let rect = rects[from];
        let wide = Rect::new(rect.x - 1, rect.y, rect.width + 2, rect.height);
        let tall = Rect::new(rect.x, rect.y - 1, rect.width, rect.height + 2);
        for other in 0..rects.len() {
            let touches = rects[other].overlaps(wide) || rects[other].overlaps(tall);
            if indices[other] == indices[from] && touches && !group.contains(&other) {
                group.push(other);
                grow(group, other, rects, indices);
            }
        }
    }
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for block in 0..rects.len() {
        if !groups.iter().any(|group| group.contains(&block)) {
            let mut group = vec![block];
            grow(&mut group, block, rects, indices);
            groups.push(group);
        }
    }
    groups
}

/// Picks the image of each tile by which of its neighbours are of the same
/// index.
fn find_tiles(rect: Rect, same: &[Rect]) -> Vec<Tile> {
    let is_same = |x: i32, y: i32| {
        same.iter()
            .any(|other| other.overlaps(Rect::new(x, y, 8, 8)))
    };
    let mut tiles = Vec::new();
    for x in (rect.x..rect.right()).step_by(8) {
        for y in (rect.y..rect.bottom()).step_by(8) {
            let left = is_same(x - 8, y);
            let right = is_same(x + 8, y);
            let up = is_same(x, y - 8);
            let down = is_same(x, y + 8);
            let (column, row) = match (left, right, up, down) {
                (true, true, true, true) => {
                    if !is_same(x + 8, y - 8) {
                        (3, 0)
                    } else if !is_same(x - 8, y - 8) {
                        (3, 1)
                    } else if !is_same(x + 8, y + 8) {
                        (3, 2)
                    } else if !is_same(x - 8, y + 8) {
                        (3, 3)
                    } else {
                        (1, 1)
                    }
                }
                (true, true, false, true) => (1, 0),
                (true, true, true, false) => (1, 2),
                (true, false, true, true) => (2, 1),
                (false, true, true, true) => (0, 1),
                (true, false, false, true) => (2, 0),
                (false, true, false, true) => (0, 0),
                (true, false, true, false) => (2, 2),
                (false, true, true, false) => (0, 2),
                // The original draws nothing where a block is one tile thick.
                _ => continue,
            };
            tiles.push(Tile {
                x: x - rect.x,
                y: y - rect.y,
                column,
                row,
            });
        }
    }
    tiles
}

// ---------------------------------------------------------------------------
// The cassette
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum CassetteStep {
    Waiting,
    Start,
    Spin(f32),
    StartRise,
    Rise(f32),
    NoticeIn,
    NoticeShown,
    Confirm,
    NoticeOut,
    StartReturn,
    Return(f32),
    Finish,
}

/// The tape that opens a chapter's B-side.
#[derive(Clone, Debug)]
pub struct Cassette {
    pub position: Point,
    /// Collected before, so it is drawn faint.
    pub ghost: bool,
    pub visible: bool,
    pub scale: Point,
    /// The bubble's middle control point and its end, if the map gives both.
    path: Option<(Point, Point)>,
    animation: Animation,
    wiggler: Wiggler,
    hover: f32,
    step: CassetteStep,
    wait: f32,
    camera_from: Point,
    camera_to: Point,
    rise_from: Point,
    rise_to: Point,
    /// How far the view has zoomed back out, once it does.
    zoom_back: Option<f32>,
}

impl Cassette {
    /// How far it hovers below `position`, in pixels.
    pub fn bob(&self) -> f32 {
        f64::from(self.hover).sin() as f32 * 2.0
    }

    /// Whether it has been picked up and is drawn over everything.
    pub fn is_collected(&self) -> bool {
        self.step != CassetteStep::Waiting
    }

    /// Its image in the gameplay atlas: a prefix and a frame number. Draw a
    /// ghost at 0.8 alpha.
    pub fn image(&self) -> (&'static str, usize) {
        let path = if self.ghost {
            "collectables/cassette/ghost"
        } else {
            "collectables/cassette/idle"
        };
        (path, self.animation.frame())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum FlightStep {
    Start,
    Move,
    Land,
}

/// The bubble that takes the player from the cassette to its second node.
#[derive(Clone, Copy, Debug)]
pub struct Flight {
    /// Where the player's feet are, between pixels.
    pub position: Point,
    /// Set while the view must be right on its target, with no delay.
    pub snaps_camera: bool,
    from: Vec2,
    control: Vec2,
    to: Vec2,
    progress: f32,
    step: FlightStep,
    wait: f32,
}

impl Flight {
    fn point_at(&self, percent: f32) -> Point {
        along_curve(self.from, self.control, self.to, percent)
    }
}

fn along_curve(from: Vec2, control: Vec2, to: Vec2, percent: f32) -> Point {
    let left = 1.0 - percent;
    let middle = (2.0 * f64::from(left) * f64::from(percent)) as f32;
    to_point(from * (left * left) + control * middle + to * (percent * percent))
}

/// The dark that comes in over the room as a bubble or a heart takes the player.
/// It keeps to real time, and stands still wherever the level does.
#[derive(Clone, Copy, Debug, Default)]
struct Veil {
    is_shown: bool,
    /// How dark it gets, which it keeps on its way out.
    opacity: f32,
    fade: f32,
}

impl Veil {
    fn show(&mut self, opacity: f32) {
        self.is_shown = true;
        self.opacity = opacity;
    }

    fn hide(&mut self) {
        self.is_shown = false;
    }

    fn update(&mut self) {
        self.fade = approach(self.fade, f32::from(u8::from(self.is_shown)), DELTA * 3.0);
    }
}

// ---------------------------------------------------------------------------
// Hearts
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum HeartStep {
    Waiting,
    /// A fake that the player is past already. It goes on the first tick.
    Vanish,
    Start,
    Freeze,
    Burst,
    Slow(f32),
    ShowPoem,
    PoemIn(f32),
    Confirm,
    PoemOut(f32),
    Finish,
    Finished,
    Fake(FakeStep),
}

/// The rest of the scene in Farewell, where the heart breaks.
#[derive(Clone, Copy, Debug, PartialEq)]
enum FakeStep {
    Start,
    Glitch { again: bool },
    GlitchFade { again: bool },
    StartPan,
    Pan(f32),
    PanBack(f32),
    Resume,
    Say { last: bool },
    Listen { last: bool },
    SongEnds,
    TextFade(f32),
    Break,
    BreakGlitch,
    Fall,
    Landing,
    Landed,
    End,
}

/// A crystal heart.
#[derive(Clone, Debug)]
pub struct Heart {
    pub position: Point,
    /// Collected before, so it is drawn faint.
    pub ghost: bool,
    pub fake: bool,
    pub visible: bool,
    /// Whether the white version is drawn on top.
    pub white: bool,
    mode: AreaMode,
    /// The map's own entity, for `Triggers::collect_heart`. A puzzle's heart
    /// has none.
    entity: Option<maps::Entity>,
    /// Brought out since this tick began. It does nothing until the next.
    is_new: bool,
    animation: Animation,
    scale: Wiggler,
    push: Wiggler,
    push_direction: Vec2,
    offset: Point,
    time: f32,
    bounce_delay: f32,
    step: HeartStep,
    wait: f32,
    pan_from: Point,
    pan_to: Point,
    /// The walls that hold the player in, and the one behind a fake.
    walls: [PlatformId; 3],
    fake_wall: Option<PlatformId>,
    /// Where the bird flies in from and to.
    bird_path: (Point, Point),
}

impl Heart {
    fn new(
        position: Point,
        entity: Option<maps::Entity>,
        walls: [PlatformId; 3],
        fake_wall: Option<PlatformId>,
        save: &SaveData,
    ) -> Heart {
        let area = save.session().area;
        let fake = fake_wall.is_some();
        Heart {
            position,
            ghost: !fake && save.mode_stats(area).heart_gem,
            fake,
            visible: true,
            white: false,
            mode: area.mode,
            entity,
            is_new: true,
            animation: Animation::new(&HEART_SPIN),
            scale: Wiggler::new(0.5, 4.0),
            push: Wiggler {
                starts_at_zero: true,
                ..Wiggler::new(0.8, 2.0)
            },
            push_direction: Vec2::ZERO,
            offset: Point::default(),
            time: 0.0,
            bounce_delay: 0.0,
            step: HeartStep::Waiting,
            wait: 0.0,
            pan_from: Point::default(),
            pan_to: Point::default(),
            walls,
            fake_wall,
            bird_path: Default::default(),
        }
    }

    /// How far it is drawn from `position`.
    pub fn offset(&self) -> Point {
        self.offset
    }

    pub fn scale(&self) -> f32 {
        add(1.0, product(self.scale.value, 0.25))
    }

    /// Whether it has been broken open and is drawn over everything.
    pub fn is_collected(&self) -> bool {
        !matches!(self.step, HeartStep::Waiting | HeartStep::Vanish)
    }

    /// Its image in the gameplay atlas: a prefix and a frame number. `white`
    /// uses `collectables/heartGem/white` with the same frame. Draw a ghost at
    /// 0.8 alpha.
    pub fn image(&self) -> (&'static str, usize) {
        let path = match self.mode {
            _ if self.fake => "collectables/heartgem/3/",
            _ if self.ghost => "collectables/heartGem/ghost",
            AreaMode::Normal => "collectables/heartGem/0/",
            AreaMode::BSide => "collectables/heartGem/1/",
            AreaMode::CSide => "collectables/heartGem/2/",
        };
        (path, self.animation.frame())
    }
}

/// An unseen wall. It stands from the tick after it is put up, unless the
/// player is in it by then.
#[derive(Clone, Copy, Debug)]
struct Barrier {
    platform: PlatformId,
    is_up: bool,
}

// ---------------------------------------------------------------------------
// The satellite in Forsaken City
// ---------------------------------------------------------------------------

/// The dashes that open it, as signs. Each lights the dish in the colour of the
/// bird that flies that way. The statue in Reflection asks for the same, and for
/// its mirror images.
const CODE: [(i32, i32); 6] = [(0, -1), (-1, 0), (1, 1), (1, -1), (-1, 0), (-1, -1)];
/// The colours and sounds of [`CODE`]..
const CODE_LIGHTS: [([u8; 3], &str); 6] = [
    (
        [0xf0, 0xf0, 0xf0],
        "event:/game/01_forsaken_city/console_white",
    ),
    (
        [0x91, 0x71, 0xf2],
        "event:/game/01_forsaken_city/console_purple",
    ),
    (
        [0x0a, 0x44, 0xe0],
        "event:/game/01_forsaken_city/console_blue",
    ),
    (
        [0xb3, 0x2d, 0x00],
        "event:/game/01_forsaken_city/console_red",
    ),
    (
        [0x91, 0x71, 0xf2],
        "event:/game/01_forsaken_city/console_purple",
    ),
    (
        [0xff, 0xcd, 0x37],
        "event:/game/01_forsaken_city/console_yellow",
    ),
];
/// One bird for each different dash in [`CODE`].
const CODE_BIRDS: [usize; 5] = [0, 1, 2, 3, 5];

/// Adds a dash to the last ones, as signs. No more count than a code has.
fn note_dash(dashes: &mut Vec<(i32, i32)>, direction: Vec2) {
    let sign = |value: f32| i32::from(value > 0.0) - i32::from(value < 0.0);
    dashes.push((sign(direction.x), sign(direction.y)));
    if dashes.len() > CODE.len() {
        dashes.remove(0);
    }
}

/// Jitter that the original draws from a generator seeded by the clock. A
/// fixed seed keeps replays exact. This is xorshift.
#[derive(Clone, Debug)]
struct Random(u32);

impl Random {
    /// From 0 up to but not including 1.
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / (1 << 24) as f32
    }

    fn below(&mut self, limit: usize) -> usize {
        (self.next() * limit as f32) as usize
    }
}

/// The dish and its computer.
///
/// Its images are in `objects/citysatellite/`. `dish` stands with the middle of
/// its foot on `position`, and so does `light`, tinted, while [`Self::light`]
/// is on. `computer`, the screen and then `computerscreenShine` have their top
/// left at [`Self::computer`]. The screen is `computerscreen` in the colour of
/// the light, or else [`Self::noise`].
#[derive(Clone, Debug)]
pub struct Satellite {
    pub position: Point,
    /// The colour that shows on the dish and the screen.
    pub light: Option<[u8; 3]>,
    noise: Animation,
    /// Whether the code can still be entered.
    is_enabled: bool,
    /// Set as it stops the rest of the level, and never taken back.
    outlasts_freeze: bool,
    dashes: Vec<(i32, i32)>,
    pulse: PulseStep,
    pulse_wait: f32,
    /// Seconds until the birds are heard to dash.
    thrust: Option<f32>,
    unlock: Option<UnlockStep>,
    unlock_wait: f32,
    birds: Vec<CodeBird>,
    /// The order in which the birds dash.
    order: Vec<usize>,
    birds_at: Vec2,
    heart_at: Vec2,
    random: Random,
}

impl Satellite {
    pub fn computer(&self) -> Point {
        Point {
            x: self.position.x + 8.0,
            y: self.position.y + 8.0,
        }
    }

    /// The image of a screen without a signal, in the gameplay atlas: a prefix
    /// and a frame number.
    pub fn noise(&self) -> (&'static str, usize) {
        let path = "objects/citysatellite/computerScreenNoise";
        (path, self.noise.frame())
    }

    /// Where it blooms, how strongly from 0 to 1, and how far. None of it
    /// gives off light.
    pub(crate) fn glows(&self) -> impl Iterator<Item = (Point, f32, f32)> {
        let at = |x: f32, y: f32| Point {
            x: self.position.x + x,
            y: self.position.y + y,
        };
        // The dish and the screen flash together.
        let flash = [at(-12.0, -44.0), at(32.0, 20.0)];
        let flash = self.light.map(|_| flash.map(|at| (at, 1.0, 8.0)));
        // It grows as the birds gather, and stays until the heart is in place.
        let gathering = match self.unlock {
            Some(UnlockStep::Gather(time)) => Some(time.min(1.0)),
            Some(UnlockStep::Start | UnlockStep::Clear | UnlockStep::Freeze) | None => None,
            Some(_) => Some(1.0),
        };
        let gathering = gathering.map(|alpha| (to_point(self.birds_at), alpha, 32.0));
        flash.into_iter().flatten().chain(gathering)
    }

    /// The birds that show the code, all in front of the dish.
    pub fn birds(&self) -> &[CodeBird] {
        &self.birds
    }
}

/// What the light does next.
#[derive(Clone, Copy, Debug)]
enum PulseStep {
    Rest,
    /// Show this place in the code.
    On(usize),
    Off(usize),
    /// Send off this bird.
    Send(usize),
    Over,
}

/// The scene in which the birds turn into the heart.
#[derive(Clone, Copy, Debug)]
enum UnlockStep {
    Start,
    Clear,
    Freeze,
    /// How far along the birds are.
    Gather(f32),
    Hatch,
    Wobble,
    Lift,
    Carry(f32),
    Release,
}

/// A bird in the colour of the dash that it shows.
///
/// While the birds turn into the heart, `collectables/heartGem/shape` grows at
/// the same place, at `heart_scale`.
#[derive(Clone, Debug)]
pub struct CodeBird {
    position: Vec2,
    pub color: [u8; 3],
    /// Negative where it faces left.
    pub scale: Point,
    pub heart_scale: f32,
    home: Vec2,
    dash: Vec2,
    speed: Vec2,
    time: f32,
    bob: f32,
    step: BirdStep,
    wait: f32,
    animation: Animation,
}

#[derive(Clone, Copy, Debug)]
enum BirdStep {
    Settle,
    Wander {
        target: Vec2,
        time: f32,
    },
    /// Slow down for this long.
    Brake(f32),
    Return {
        from: Vec2,
        time: f32,
    },
    Launch,
    Dash(f32),
    Rest,
    Transform {
        color: [u8; 3],
        time: f32,
    },
}

impl CodeBird {
    /// Where the heart grows. The bird itself is [`Self::bob`] lower.
    pub fn position(&self) -> Point {
        to_point(self.position)
    }

    pub fn bob(&self) -> f32 {
        self.bob
    }

    /// Its image in the gameplay atlas: a prefix and a frame number.
    pub fn image(&self) -> (&'static str, usize) {
        ("scenery/flutterbird/flap", self.animation.frame())
    }

    fn start(&mut self, step: BirdStep) {
        self.step = step;
        self.wait = 0.0;
    }

    fn face(&mut self, x: f32) {
        if x != 0.0 {
            self.scale.x = x.signum();
        }
    }

    fn push(&mut self, push: Vec2, most: f32, delta: f32) {
        self.speed += push * delta;
        if self.speed.length() > most {
            self.speed = unit(self.speed) * most;
        }
        self.position += self.speed * delta;
    }

    fn brake(&mut self, amount: f32, delta: f32) {
        let step = amount * delta;
        self.speed = if self.speed.length() < step {
            Vec2::ZERO
        } else {
            self.speed + unit(self.speed * -1.0) * step
        };
        self.position += self.speed * delta;
    }

    fn update(&mut self, random: &mut Random, delta: f32) {
        self.time += delta;
        self.bob = product(self.time, 2.0).sin() as f32;
        self.animation.update(delta);
        if self.wait > 0.0 {
            self.wait -= delta;
        } else {
            self.run(random, delta);
        }
    }

    /// Runs up to where it waits for the next tick.
    fn run(&mut self, random: &mut Random, delta: f32) {
        match self.step {
            BirdStep::Settle => {
                self.speed = Vec2::ZERO;
                self.wander(random, delta);
            }
            BirdStep::Wander { target, time }
                if time < 1.0 && (target - self.position).length() > 8.0 =>
            {
                let direction = unit(target - self.position);
                self.push(direction * 420.0, 90.0, delta);
                self.face(direction.x);
                let time = time + delta;
                self.step = BirdStep::Wander { target, time };
            }
            BirdStep::Wander { .. } => self.wander(random, delta),
            BirdStep::Brake(left) if left > 0.0 => {
                self.brake(200.0, delta);
                self.step = BirdStep::Brake(left - delta);
            }
            BirdStep::Brake(_) => {
                let from = self.position;
                self.face((self.home + self.dash * 8.0).x - from.x);
                self.step = BirdStep::Return { from, time: 0.0 };
                self.run(random, delta);
            }
            BirdStep::Return { from, time } => {
                let to = self.home + self.dash * 8.0;
                if time < 1.0 {
                    self.position = from + (to - from) * cube_in_out(time);
                    let time = add(time, product(delta, 1.5));
                    self.step = BirdStep::Return { from, time };
                } else {
                    self.position = to;
                    self.wait = 0.2;
                    self.step = BirdStep::Launch;
                }
            }
            BirdStep::Launch => {
                self.face(self.dash.x);
                self.speed = self.dash * 300.0;
                self.step = BirdStep::Dash(0.4);
                self.run(random, delta);
            }
            BirdStep::Dash(left) if left > 0.0 => {
                self.brake(800.0, delta);
                self.step = BirdStep::Dash(left - delta);
            }
            BirdStep::Dash(_) => {
                self.wait = 0.4;
                self.step = BirdStep::Rest;
            }
            // The original changes routines here, which takes a tick.
            BirdStep::Rest => self.step = BirdStep::Settle,
            BirdStep::Transform { color, time } if time < 1.0 => {
                let direction = unit(self.home - self.position);
                let most = ((1.0 - f64::from(time)) * 200.0) as f32;
                self.push(direction * 400.0, most.max(20.0), delta);
                self.color = color.map(|part| lerp(f32::from(part), 255.0, time) as u8);
                self.heart_scale = ((f64::from(time) - 0.75) * 4.0).max(0.0) as f32;
                let left = 1.0 - self.heart_scale;
                // Once it has shrunk to nothing it no longer faces anywhere.
                let side = match direction.x {
                    x if self.scale.x == 0.0 || x == 0.0 => self.scale.x,
                    x => x,
                };
                self.scale = Point {
                    x: if side == 0.0 {
                        0.0
                    } else {
                        side.signum() * left
                    },
                    y: left,
                };
                let time = add(time, quotient(delta, 3.0));
                self.step = BirdStep::Transform { color, time };
            }
            BirdStep::Transform { .. } => {}
        }
    }

    /// Heads for somewhere else around its home.
    fn wander(&mut self, random: &mut Random, delta: f32) {
        let angle = f64::from((product(random.next(), PI) * 2.0) as f32);
        let reach = (16.0 + product(random.next(), 40.0)) as f32;
        let away = vec2(angle.cos() as f32 * reach, angle.sin() as f32 * reach);
        let target = self.home + away;
        self.step = BirdStep::Wander { target, time: 0.0 };
        self.run(random, delta);
    }
}

// ---------------------------------------------------------------------------
// The statue in Reflection
// ---------------------------------------------------------------------------

/// The statue that gives its heart once its four torches burn.
///
/// Its images are in `objects/reflectionHeart/`, all behind the player. `statue`
/// has the middle of its foot one pixel below `position`. A `gem` is centred on
/// each of [`Self::gems`], tinted.
#[derive(Clone, Debug)]
pub struct Statue {
    pub position: Point,
    pub torches: [Torch; 4],
    /// The scale of `collectables/heartgem/white00`, centred on
    /// [`Self::heart_place`], while the heart grows.
    pub heart_scale: Option<f32>,
    /// What flies into the growing heart, in front of everything.
    pub orbs: Vec<Orb>,
    /// The middle of the row of gems.
    gems_at: Point,
    /// Whether a code can still be entered.
    is_enabled: bool,
    dashes: Vec<(i32, i32)>,
    step: Option<StatueStep>,
    wait: f32,
    random: Random,
}

impl Statue {
    /// Where the heart comes out.
    pub fn heart_place(&self) -> Point {
        Point {
            x: self.position.x,
            y: self.position.y - 52.0,
        }
    }

    /// The code of the first torch, in colours. The hint below each torch tells
    /// how to turn it.
    pub fn gems(&self) -> [(Point, [u8; 3]); 6] {
        std::array::from_fn(|place| {
            let at = Point {
                x: self.gems_at.x + (place as f32 - 2.5) * 24.0,
                y: self.gems_at.y,
            };
            (at, CODE_LIGHTS[place].0)
        })
    }
}

/// The scene in which the heart comes out of the statue.
#[derive(Clone, Copy, Debug)]
enum StatueStep {
    Start,
    /// Send out this orb.
    Send(usize),
    /// How big the heart is.
    Grow(f32),
}

/// One of the statue's torches.
#[derive(Clone, Debug)]
pub struct Torch {
    pub position: Point,
    /// Seconds until it burns, once its code has been entered.
    delay: Option<f32>,
    flame: Option<Animation>,
}

impl Torch {
    pub fn is_lit(&self) -> bool {
        self.flame.is_some()
    }

    /// Its image in the gameplay atlas: a prefix and a frame number. Put the
    /// image's pixel (32, 64) on `position`. `objects/reflectionHeart/hint`,
    /// with the torch's index as its frame, is centred 28 pixels below.
    pub fn image(&self) -> (&'static str, usize) {
        let frame = self.flame.map_or(0, |flame| flame.frame());
        ("objects/reflectionHeart/torch", frame)
    }

    fn light(&mut self, random: &mut Random) {
        let mut flame = Animation::new(&TORCH_LIT);
        flame.index = random.below(TORCH_LIT.len());
        self.flame = Some(flame);
    }
}

/// A light that bursts out of the statue and then flies into its heart. Draw
/// `collectables/heartGem/orb` centred on its position.
#[derive(Clone, Debug)]
pub struct Orb {
    position: Vec2,
    pub scale: Point,
    pub rotation: f32,
    pub alpha: f32,
    direction: Vec2,
    speed: f32,
    /// Seconds until it turns to the heart.
    delay: f32,
    /// The way to the heart: its start, its bend and how long it takes.
    path: Option<(Vec2, Vec2, f32)>,
    percent: f32,
}

impl Orb {
    pub fn position(&self) -> Point {
        to_point(self.position)
    }

    fn new(position: Vec2, random: &mut Random) -> Orb {
        let delay = add(0.7, product(random.next(), 0.3));
        let speed = add(80.0, product(random.next(), 40.0));
        let angle = f64::from(random.next() * (PI * 2.0));
        Orb {
            position,
            scale: Point { x: 1.0, y: 1.0 },
            rotation: 0.0,
            alpha: 1.0,
            direction: vec2(angle.cos() as f32, angle.sin() as f32),
            speed,
            delay,
            path: None,
            percent: 0.0,
        }
    }

    /// Returns whether it is still there.
    fn update(&mut self, heart: Vec2, random: &mut Random) -> bool {
        let angle = |at: Vec2| f64::from(at.y).atan2(f64::from(at.x)) as f32;
        let stretch = |amount: f32| Point {
            x: add(0.5, product(amount, 0.02)).min(2.0),
            y: add(0.5, -product(amount, 0.004)).max(0.05),
        };
        let Some((from, bend, duration)) = self.path else {
            self.position += self.direction * self.speed * DELTA;
            self.speed = approach(self.speed, 0.0, DELTA * 120.0);
            self.rotation = angle(self.direction);
            self.scale = stretch(self.speed);
            self.delay -= DELTA;
            if self.delay <= 0.0 {
                let way = heart - self.position;
                let straight = unit(way);
                let share = add(0.05, product(random.next(), 0.45));
                let mut aside = vec2(-straight.y, straight.x) * way.length() * share;
                // It bends towards where it goes, if that is more to the side.
                let bends_back = aside.x == 0.0 || (aside.x > 0.0) != (way.x > 0.0);
                if way.x.abs() > way.y.abs() && bends_back {
                    aside = aside * -1.0;
                }
                let bend = (self.position + heart) * 0.5 + aside;
                let duration = add(0.3, f64::from(random.next() * 0.25));
                self.path = Some((self.position, bend, duration));
            }
            return true;
        };
        if self.percent >= 1.0 {
            return false;
        }
        self.percent = approach(self.percent, 1.0, quotient(DELTA, duration) as f32);
        let eased = cube_in(self.percent);
        let point = |percent| to_vector(along_curve(from, bend, heart, percent));
        self.position = point(eased);
        let mut last = from;
        let mut length = 0.0_f32;
        for part in 1..=10 {
            let at = point(part as f32 / 10.0);
            length += (at - last).length();
            last = at;
        }
        let nearness = if eased <= 0.5 {
            eased * 2.0
        } else {
            (1.0 - (f64::from(eased) - 0.5) * 2.0) as f32
        };
        self.scale = stretch(nearness * length);
        self.alpha = 1.0 - eased;
        self.rotation = angle(point(cube_in(add(self.percent, 0.01))) - self.position);
        true
    }
}

/// What the statue plays as it takes in a dash, where the player is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DashSound {
    pub event: &'static str,
    pub parameter: (&'static str, f32),
}

// ---------------------------------------------------------------------------
// The room
// ---------------------------------------------------------------------------

/// The hearts, cassette and cassette blocks of one room.
#[derive(Clone, Debug)]
pub struct Collectibles {
    area: AreaKey,
    room: Rect,
    spawns: Vec<Point>,
    beat: Option<Beat>,
    blocks: Vec<Block>,
    groups: Vec<Group>,
    /// Counts the depths given out.
    orders: u32,
    /// Blocks and pickups left for after the player's update.
    late_blocks: Vec<usize>,
    pickups_lead: bool,
    pickups_late: bool,
    /// Whether the beat was added before the pickup.
    is_beat_older: bool,
    beat_late: bool,
    cassette: Option<Cassette>,
    heart: Option<Heart>,
    pub(crate) heart_orbs: Vec<Orb>,
    orb_target: Option<Vec2>,
    orb_random: Random,
    satellite: Option<Satellite>,
    statue: Option<Statue>,
    /// The walls for a heart that a puzzle has yet to bring out.
    puzzle_walls: Option<[PlatformId; 3]>,
    barriers: Vec<Barrier>,
    walls: Vec<PlatformId>,
    voices: Vec<Voice>,
    effects: Vec<Effect>,

    time_rate: f32,
    is_frozen: bool,
    control: Control,
    flight: Option<Flight>,
    zoom: Option<Zoom>,
    poem: Option<Poem>,
    notice: Option<Notice>,
    veil: Veil,
    glitch: f32,
    bird: Option<Bird>,
    can_pause: bool,
    can_retry: bool,
}

impl Collectibles {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        tour.all("cassette", self.cassette.iter_mut().map(|it| &mut it.position));
        tour.all("heart", self.heart.iter_mut().map(|it| &mut it.position));
        tour.all("site bird", self.bird.iter_mut().map(|it| &mut it.position));
    }

    /// Creates what the map puts in the room and adds the platforms to `world`.
    /// Everything that can be fixed to a block has to load after this and
    /// before [`Collectibles::begin`].
    ///
    /// `beat` comes from [`Collectibles::leave`] of the room before, or of
    /// this one after a death.
    pub fn load(
        room: &Room,
        save: &SaveData,
        world: &mut solids::World,
        beat: Option<Beat>,
        entry: Entry,
    ) -> Collectibles {
        let session = save.session();
        let area = session.area;
        let bounds = room.bounds;
        // After a spawn the player is the newest thing in the room.
        let leads = entry == Entry::Spawn;
        let mut collectibles = Collectibles {
            heart_orbs: Vec::new(),
            orb_target: None,
            orb_random: Random(0x9E37_79B9),
            area,
            room: Rect::new(bounds.x, bounds.y, bounds.width, bounds.height),
            spawns: room.spawns.clone(),
            beat: beat.map(|beat| Beat {
                leads: beat.leads || leads,
                ..beat
            }),
            blocks: Vec::new(),
            groups: Vec::new(),
            orders: 0,
            late_blocks: Vec::new(),
            pickups_lead: leads,
            pickups_late: false,
            is_beat_older: true,
            beat_late: false,
            cassette: None,
            heart: None,
            satellite: None,
            statue: None,
            puzzle_walls: None,
            barriers: Vec::new(),
            walls: Vec::new(),
            voices: Vec::new(),
            effects: Vec::new(),
            time_rate: 1.0,
            is_frozen: false,
            control: Control::Free,
            flight: None,
            zoom: None,
            poem: None,
            notice: None,
            veil: Veil::default(),
            glitch: 0.0,
            bird: None,
            can_pause: true,
            can_retry: true,
        };
        if let Some(beat) = &collectibles.beat
            && beat.song.is_some()
        {
            collectibles.voices.push(Voice::MusicMute);
            if beat.lead == 0 {
                collectibles.voices.push(Voice::Song);
            }
        }
        for entity in &room.entities {
            collectibles.add(entity, save, world);
        }
        collectibles.group_blocks(world);

        if collectibles.blocks.is_empty() {
            collectibles.drop_beat();
        } else if collectibles.beat.is_none()
            && (area.mode != AreaMode::Normal || !session.cassette)
        {
            // It joins the room right after the first block.
            let first = HANDLED
                .iter()
                .filter_map(|name| {
                    let place = room.entities.iter().position(|entity| entity.name == *name);
                    place.map(|place| (place, *name))
                })
                .min();
            collectibles.is_beat_older = first.is_some_and(|(_, name)| name == "cassetteBlock");
            let beat = Beat::new(area, leads);
            if beat.song.is_some() {
                collectibles.start_voice(
                    Voice::MusicMute,
                    "snapshot:/music_mains_mute",
                    None,
                    None,
                );
            }
            collectibles.beat = Some(beat);
        }
        collectibles
    }

    fn add(&mut self, entity: &maps::Entity, save: &SaveData, world: &mut solids::World) {
        let session = save.session();
        let room = self.room;
        let place = |local: Point| Point {
            x: room.x as f32 + local.x,
            y: room.y as f32 + local.y,
        };
        let position = place(entity.position);
        match entity.name.as_str() {
            "cassetteBlock" => {
                let rect = Rect::new(
                    position.x as i32,
                    position.y as i32,
                    entity.width,
                    entity.height,
                );
                let id = world.add_solid(rect);
                world.set_surface_sound(id, 35);
                platform(world, id).collidable = false;
                self.blocks.push(Block {
                    platform: id,
                    index: entity.attributes.int("index").unwrap_or(0),
                    tiles: Vec::new(),
                    height: PRESSED_DEPTH,
                    depth: 0,
                    origin: (0, 0),
                    is_activated: false,
                    order: 0,
                    leader: 0,
                    tempo: entity.attributes.float("tempo").unwrap_or(1.0),
                });
            }
            "cassette" if !session.cassette => {
                let path = match entity.nodes[..] {
                    [control, end, ..] => Some((place(control), place(end))),
                    _ => None,
                };
                self.cassette = Some(Cassette {
                    position,
                    ghost: save.areas[self.area.id].cassette,
                    visible: true,
                    scale: Point { x: 1.0, y: 1.0 },
                    path,
                    animation: Animation::new(&CASSETTE_IDLE),
                    wiggler: Wiggler::new(0.25, 4.0),
                    hover: 0.0,
                    step: CassetteStep::Waiting,
                    wait: 0.0,
                    camera_from: Point::default(),
                    camera_to: Point::default(),
                    rise_from: Point::default(),
                    rise_to: Point::default(),
                    zoom_back: None,
                });
            }
            "blackGem" if !session.heart_gem || self.area.mode != AreaMode::Normal => {
                let fake = entity.attributes.bool("fake").unwrap_or(false);
                let walls = self.add_walls(world);
                let fake_wall = fake.then(|| {
                    let (x, y) = (position.x as i32 + 160, position.y as i32 - 200);
                    let id = add_unseen_wall(world, Rect::new(x, y, 8, 400));
                    self.walls.push(id);
                    id
                });
                let entity = Some(entity.clone());
                self.heart = Some(Heart::new(position, entity, walls, fake_wall, save));
            }
            name @ (SATELLITE | STATUE) => {
                if !session.heart_gem {
                    self.puzzle_walls = Some(self.add_walls(world));
                }
                match entity.nodes[..] {
                    [birds, heart, ..] if name == SATELLITE => {
                        self.add_satellite(position, place(birds), place(heart), save);
                    }
                    [a, b, c, d, gems, ..] if name == STATUE => {
                        self.add_statue(position, [a, b, c, d].map(place), place(gems), save);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Adds the walls that hold the player in once they take the heart. They
    /// are here from the start because platforms may only join a room as it
    /// loads.
    fn add_walls(&mut self, world: &mut solids::World) -> [PlatformId; 3] {
        let room = self.room;
        let walls = [
            Rect::new(room.right(), room.y, 8, room.height),
            Rect::new(room.x - 8, room.y, 8, room.height),
            Rect::new(room.x, room.y - 8, room.width, 8),
        ]
        .map(|rect| add_unseen_wall(world, rect));
        self.walls.extend(walls);
        walls
    }

    fn group_blocks(&mut self, world: &solids::World) {
        let rects: Vec<Rect> = self
            .blocks
            .iter()
            .filter_map(|block| world.platform(block.platform))
            .map(|platform| platform.rect)
            .collect();
        let indices: Vec<i32> = self.blocks.iter().map(|block| block.index).collect();
        for members in find_groups(&rects, &indices) {
            let around = members.iter().map(|block| rects[*block]);
            let left = around.clone().map(|rect| rect.x).min().unwrap_or(0);
            let right = around.clone().map(Rect::right).max().unwrap_or(0);
            let top = around.clone().map(|rect| rect.y).min().unwrap_or(0);
            let bottom = around.map(Rect::bottom).max().unwrap_or(0);
            let origin = ((left as f32 + (right - left) as f32 / 2.0) as i32, bottom);
            for &member in &members {
                let rect = rects[member];
                let same: Vec<Rect> = rects
                    .iter()
                    .zip(&indices)
                    .filter(|(_, index)| **index == indices[member])
                    .map(|(rect, _)| *rect)
                    .collect();
                let block = &mut self.blocks[member];
                block.leader = members[0];
                block.origin = (origin.0 - rect.x, origin.1 - rect.y);
                block.tiles = find_tiles(rect, &same);
            }
            let soften = |size: i32| {
                let share = clamp((size - 32) as f32 / 64.0, 0.0, 1.0);
                (f64::from(share) * (f64::from(0.2_f32) - 1.0) + 1.0) as f32
            };
            self.groups.push(Group {
                members,
                wiggler: Wiggler::new(0.3, 3.0),
                softness: (soften(right - left), soften(bottom - top)),
                scale: (1.0, 1.0),
            });
        }
    }

    /// Sets the blocks to where the beat is. Call it once the player and
    /// everything that is fixed to a platform are in the room.
    #[must_use]
    pub fn begin(
        &mut self,
        world: &mut solids::World,
        player: &Player,
        save: &SaveData,
    ) -> Vec<Effect> {
        for block in 0..self.blocks.len() {
            self.refresh_depth(block, world, Some(player));
        }
        if let Some(beat) = &mut self.beat {
            // The first block with a tempo of its own sets it for the room.
            let tempo = self.blocks.iter().map(|block| block.tempo);
            beat.tempo = tempo.into_iter().find(|tempo| *tempo != 1.0).unwrap_or(1.0);
            let indices = self.blocks.iter().map(|block| block.index + 1);
            beat.indices = indices.max().unwrap_or(0).max(2);
            // Late in a turn the next one is so close that it must not be the
            // turn of the blocks the player arrives at.
            let back = if beat.beat % BEATS_PER_SWITCH >= 5 {
                2
            } else {
                1
            };
            beat.index = beat.indices - back;
            let index = beat.index;
            for block in 0..self.blocks.len() {
                let activated = self.blocks[block].index == index;
                self.blocks[block].is_activated = activated;
                platform(world, self.blocks[block].platform).collidable = activated;
                self.refresh_depth(block, world, Some(player));
                if !activated {
                    self.blocks[block].height -= PRESSED_DEPTH;
                    let platform = platform(world, self.blocks[block].platform);
                    platform.rect = platform.rect.offset(0, PRESSED_DEPTH);
                }
                self.enable_fixtures(block, activated);
            }
        }
        if let Some(heart) = &mut self.heart
            && heart.fake
        {
            let is_past = player.position().0 as f32 > heart.position.x;
            if is_past || save.session().flag(FAKE_HEART_FLAG) {
                heart.visible = false;
                heart.step = HeartStep::Vanish;
            } else if let Some(wall) = heart.fake_wall {
                self.barriers.push(Barrier {
                    platform: wall,
                    is_up: false,
                });
            }
        }
        self.take_effects()
    }

    /// Ends the beat for good, as the bird in Farewell does. Every block turns
    /// off.
    #[must_use]
    pub fn end_beat(&mut self) -> Vec<Effect> {
        self.stop_blocks();
        self.drop_beat();
        self.take_effects()
    }

    /// Leaves the room, with the beat for the next one. To leave the level,
    /// call [`Collectibles::end_beat`] first.
    pub fn leave(mut self) -> (Option<Beat>, Vec<Effect>) {
        self.stop_voice(Voice::Preview);
        self.stop_voice(Voice::Heart);
        self.stop_voice(Voice::Birds);
        self.stop_voice(Voice::Static);
        (self.beat, self.effects)
    }

    // What the rest of the game may ask

    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// How a block's images are stretched from its `origin`.
    pub fn block_scale(&self, block: &Block) -> (f32, f32) {
        self.groups
            .iter()
            .find(|group| group.members[0] == block.leader)
            .map_or((1.0, 1.0), |group| group.scale)
    }

    /// Whether this platform is a cassette block. Berries cannot be collected
    /// on one, and its surface sound is 35.
    pub fn is_block(&self, id: PlatformId) -> bool {
        self.blocks.iter().any(|block| block.platform == id)
    }

    /// Whether this platform is one of the unseen walls. Nobody can climb them,
    /// slide down them or jump off them. Their surface sound is 33.
    pub fn is_wall(&self, id: PlatformId) -> bool {
        self.walls.contains(&id)
    }

    pub fn beat(&self) -> Option<&Beat> {
        self.beat.as_ref()
    }

    pub fn cassette(&self) -> Option<&Cassette> {
        self.cassette.as_ref()
    }

    pub fn heart(&self) -> Option<&Heart> {
        self.heart.as_ref()
    }

    /// Puts the heart here, as the Summit's altar does.
    pub fn move_heart(&mut self, to: Point) {
        if let Some(heart) = &mut self.heart {
            heart.position = to;
        }
    }

    pub fn satellite(&self) -> Option<&Satellite> {
        self.satellite.as_ref()
    }

    pub fn statue(&self) -> Option<&Statue> {
        self.statue.as_ref()
    }

    /// How fast the game runs. The original slows the whole level down.
    pub fn time_rate(&self) -> f32 {
        self.time_rate
    }

    pub fn is_frozen(&self) -> bool {
        self.is_frozen
    }

    pub fn control(&self) -> Control {
        match self.flight {
            Some(_) => Control::Flight,
            None => self.control,
        }
    }

    pub fn flight(&self) -> Option<&Flight> {
        self.flight.as_ref()
    }

    pub fn zoom(&self) -> Option<Zoom> {
        self.zoom
    }

    pub fn poem(&self) -> Option<&Poem> {
        self.poem.as_ref()
    }

    pub fn notice(&self) -> Option<Notice> {
        self.notice
    }

    /// How dark it is over the room, from 0 to 1. Cover it with black at 0.85
    /// times this opacity.
    pub fn darkness(&self) -> f32 {
        self.veil.opacity * self.veil.fade
    }

    /// Moves the dark on by a tick. Call this before anything else in every tick
    /// that is not a pause, a skip or a room change.
    pub fn update_darkness(&mut self) {
        self.veil.update();
    }

    /// Whether the player is in front of the dark, as a bubble or a heart's burst
    /// brings them there.
    pub fn player_in_front(&self) -> bool {
        let is_flying = self
            .flight
            .is_some_and(|flight| flight.step != FlightStep::Start);
        let has_burst = self.heart.as_ref().is_some_and(|heart| {
            use HeartStep as Step;
            !matches!(
                heart.step,
                Step::Waiting | Step::Vanish | Step::Start | Step::Freeze | Step::Burst
            )
        });
        is_flying || has_burst
    }

    /// How badly the picture is torn, from 0 to 1.
    pub fn glitch(&self) -> f32 {
        self.glitch
    }

    pub fn bird(&self) -> Option<&Bird> {
        self.bird.as_ref()
    }

    pub fn can_pause(&self) -> bool {
        self.can_pause
    }

    pub fn can_retry(&self) -> bool {
        self.can_retry
    }

    /// Whether the pause menu offers to skip, with
    /// [`Collectibles::skip_cutscene`].
    pub fn in_cutscene(&self) -> bool {
        self.heart.as_ref().is_some_and(|heart| {
            heart.fake && heart.is_collected() && heart.step != HeartStep::Start
        })
    }

    // The tick

    /// Brings out the heart of a puzzle in this room, now that it is solved or
    /// as a room loads in which it was. Does nothing if the heart is out
    /// already, or was taken in this session.
    fn spawn_heart(&mut self, position: Point, save: &SaveData) {
        if let Some(walls) = self.puzzle_walls.take() {
            self.heart = Some(Heart::new(position, None, walls, None, save));
            // It is newer than the player, even in a room they start in.
            self.pickups_lead = false;
        }
    }

    /// Runs what comes before the player's update.
    #[must_use]
    pub fn before_player(&mut self, stage: &mut Stage) -> Vec<Effect> {
        if let Some(heart) = &mut self.heart {
            heart.is_new = false;
        }
        self.update_satellite(stage);
        self.update_statue(stage);
        for barrier in &mut self.barriers {
            barrier.is_up = true;
        }
        // The flight and the heart's burst bring the player to the front.
        let is_flying = self
            .flight
            .is_some_and(|flight| flight.step != FlightStep::Start);
        let step = self.heart.as_ref().map(|heart| heart.step);
        let has_burst = matches!(step, Some(HeartStep::Slow(_) | HeartStep::ShowPoem));
        let depth = player_depth(
            stage.player().map(|player| &*player),
            is_flying || has_burst,
        );
        if depth != 0 {
            // Coming back to depth 0 makes the player the newest there.
            self.pickups_lead = true;
            if let Some(beat) = &mut self.beat {
                beat.leads = true;
            }
        }
        let mut order: Vec<usize> = (0..self.blocks.len()).collect();
        order.sort_by_key(|block| {
            let block = &self.blocks[*block];
            (-block.depth, block.order)
        });
        let first = order.partition_point(|block| self.blocks[*block].depth > depth);
        self.late_blocks = order.split_off(first);
        let (ahead, beside) = order.split_at(order.partition_point(|b| self.blocks[*b].depth > 0));
        for &block in ahead {
            self.update_block(block, stage);
        }
        // A heart that was touched is in front of the player, except while it
        // brings them to the front too. That ends with the fall.
        let is_ahead = matches!(step, Some(HeartStep::Freeze | HeartStep::Burst))
            || self.control == Control::Dummy;
        self.pickups_late = !self.pickups_lead || is_ahead;
        self.beat_late = self.beat.as_ref().is_some_and(|beat| !beat.leads);
        self.update_middle(stage, !self.pickups_late, !self.beat_late);
        for &block in beside {
            self.update_block(block, stage);
        }
        self.take_effects()
    }

    /// Lets the player touch the heart and the cassette.
    #[must_use]
    pub fn touch(&mut self, stage: &mut Stage) -> Vec<Effect> {
        if self.flight.is_none() {
            self.touch_heart(stage);
            self.touch_cassette(stage);
        }
        self.take_effects()
    }

    /// Runs what comes after the player's update.
    #[must_use]
    pub fn update(&mut self, stage: &mut Stage) -> Vec<Effect> {
        let pickups = std::mem::take(&mut self.pickups_late);
        let beat = std::mem::take(&mut self.beat_late);
        self.update_middle(stage, pickups, beat);
        for block in std::mem::take(&mut self.late_blocks) {
            self.update_block(block, stage);
        }
        self.update_barriers(stage);
        self.take_effects()
    }

    /// Runs a tick in which the rest of the level stands still.
    #[must_use]
    pub fn update_frozen(&mut self, stage: &mut Stage) -> Vec<Effect> {
        let has_notice = self.notice.is_some();
        if let Some(heart) = &mut self.heart {
            heart.is_new = false;
        }
        if self
            .satellite
            .as_ref()
            .is_some_and(|satellite| satellite.outlasts_freeze)
        {
            self.update_satellite(stage);
        }
        self.update_pickups(stage);
        if has_notice && let Some(notice) = &mut self.notice {
            notice.time += stage.delta;
        }
        self.take_effects()
    }

    /// Call this whenever a pause of `seconds` starts or replaces a shorter
    /// one. The song plays on through it, so the beat has to keep up.
    #[must_use]
    pub fn freeze(&mut self, stage: &mut Stage, seconds: f32) -> Vec<Effect> {
        self.advance_beat(stage, seconds);
        self.take_effects()
    }

    /// Runs the pickups, the beat or both, whichever is further back first. A
    /// cassette comes to the front in the update after it is touched.
    fn update_middle(&mut self, stage: &mut Stage, pickups: bool, beat: bool) {
        let is_collected = self.cassette.as_ref().is_some_and(|cassette| {
            cassette.is_collected() && !matches!(cassette.step, CassetteStep::Start)
        });
        let beat_first = self.is_beat_older || is_collected;
        if beat && beat_first {
            self.update_beat(stage);
        }
        if pickups {
            self.update_pickups(stage);
        }
        if beat && !beat_first {
            self.update_beat(stage);
        }
    }

    fn update_pickups(&mut self, stage: &mut Stage) {
        self.update_heart(stage);
        self.update_cassette(stage);
    }

    fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    fn sound(&mut self, event: &'static str, position: Option<Point>) {
        self.effects.push(Effect::Sound { event, position });
    }

    fn start_voice(
        &mut self,
        voice: Voice,
        event: &'static str,
        position: Option<Point>,
        parameter: Option<(&'static str, f32)>,
    ) {
        self.voices.push(voice);
        self.effects.push(Effect::VoiceStarted {
            voice,
            event,
            position,
            parameter,
        });
    }

    fn stop_voice(&mut self, voice: Voice) {
        if self.voices.contains(&voice) {
            self.voices.retain(|playing| *playing != voice);
            self.effects.push(Effect::VoiceStopped(voice));
        }
    }

    // The beat

    fn stop_blocks(&mut self) {
        for block in &mut self.blocks {
            block.is_activated = false;
        }
        self.stop_voice(Voice::Song);
    }

    fn drop_beat(&mut self) {
        self.stop_voice(Voice::MusicMute);
        self.stop_voice(Voice::Song);
        self.beat = None;
    }

    fn update_beat(&mut self, stage: &mut Stage) {
        let Some(beat) = &mut self.beat else {
            return;
        };
        if beat.has_song {
            let time = beat.tempo * stage.delta;
            self.advance_beat(stage, time);
        } else {
            beat.has_song = true;
            self.sound("event:/game/general/cassette_block_switch_2", None);
        }
    }

    fn advance_beat(&mut self, stage: &mut Stage, time: f32) {
        let Some(beat) = &mut self.beat else {
            return;
        };
        beat.timer += time;
        if beat.timer < BEAT_TIME {
            return;
        }
        // At most one beat at a time. The rest waits for the next tick.
        beat.timer -= BEAT_TIME;
        beat.beat = (beat.beat + 1) % SONG_BEATS;
        let song = beat.song;
        match beat.beat % BEATS_PER_SWITCH {
            0 => {
                beat.index = (beat.index + 1) % beat.indices;
                for block in &mut self.blocks {
                    block.is_activated = block.index == beat.index;
                }
                if song.is_some() {
                    self.sound("event:/game/general/cassette_block_switch_2", None);
                }
            }
            7 => {
                let next = (beat.index + 1) % beat.indices;
                for block in 0..self.blocks.len() {
                    if self.blocks[block].index == next || self.blocks[block].is_activated {
                        self.warn_block(block, stage);
                    }
                }
            }
            4 if song.is_some() => {
                self.sound("event:/game/general/cassette_block_switch_1", None);
            }
            _ => {}
        }
        let Some(beat) = &mut self.beat else {
            return;
        };
        if beat.lead > 0 {
            beat.lead -= 1;
            if beat.lead > 0 {
                return;
            }
            beat.beat = 0;
            if let Some(song) = song {
                self.start_voice(Voice::Song, song, None, None);
            }
        }
        let Some(note) = self.beat.as_ref().map(Beat::note) else {
            return;
        };
        if song.is_none() {
            self.effects.push(Effect::MusicNote(note));
        } else if self.voices.contains(&Voice::Song) {
            self.effects.push(Effect::VoiceSet {
                voice: Voice::Song,
                parameter: "sixteenth_note",
                value: note,
            });
        }
    }

    // Blocks

    /// Moves a block a little a beat before it switches.
    fn warn_block(&mut self, block: usize, stage: &mut Stage) {
        let is_solid = platform(stage.world, self.blocks[block].platform).collidable;
        self.shift_block(block, if is_solid { 1 } else { -1 }, stage);
        self.refresh_visuals(block, stage);
    }

    fn update_block(&mut self, block: usize, stage: &mut Stage) {
        let leader = self.blocks[block].leader;
        let group = self
            .groups
            .iter()
            .position(|group| group.members[0] == leader)
            .expect("every block is in a group");
        if leader == block {
            self.groups[group].wiggler.update(stage.delta);
        }
        let id = self.blocks[block].platform;
        let platform = platform(stage.world, id);
        platform.lift_speed = [0.0; 2];
        let is_solid = platform.collidable;
        let is_activated = self.blocks[block].is_activated;
        if leader == block && is_activated && !is_solid {
            let members = self.groups[group].members.clone();
            // The first one that cannot make room stops the search, but a
            // player that an earlier one lifted stays up.
            if members
                .iter()
                .all(|member| self.make_room(*member, &members, stage))
            {
                for member in members {
                    let id = self.blocks[member].platform;
                    self::platform(stage.world, id).collidable = true;
                    self.enable_fixtures(member, true);
                    self.shift_block(member, -1, stage);
                }
                self.groups[group].wiggler.start();
            }
        } else if !is_activated && is_solid {
            self.shift_block(block, 1, stage);
            self::platform(stage.world, id).collidable = false;
            self.enable_fixtures(block, false);
        }
        self.refresh_visuals(block, stage);
    }

    /// Lifts a player who is inside the block onto it. Returns whether nobody
    /// is in the way any more.
    fn make_room(&self, block: usize, members: &[usize], stage: &mut Stage) -> bool {
        let id = self.blocks[block].platform;
        let rect = platform(stage.world, id).rect;
        let flight = self.flight.as_ref();
        let Some(hitbox) = stage.player().map(|player| player_area(flight, player)) else {
            return true;
        };
        if !rect.overlaps(hitbox) {
            return true;
        }
        let is_deep = members.iter().any(|member| {
            let other = platform(stage.world, self.blocks[*member].platform);
            *member != block && other.rect.offset(0, LIFT_REACH).overlaps(hitbox)
        });
        if is_deep {
            return false;
        }
        let was = std::mem::replace(&mut platform(stage.world, id).collidable, true);
        let rise =
            (1..=LIFT_REACH).find(|rise| stage.world.solid_at(hitbox.offset(0, -rise)).is_none());
        platform(stage.world, id).collidable = was;
        if let Some(rise) = rise
            && let Some(player) = stage.player()
        {
            let (x, y) = player.position();
            player.set_position((x, y - rise));
        }
        rise.is_some()
    }

    /// Moves a block down by `amount` pixels, with whoever is on it.
    fn shift_block(&mut self, block: usize, amount: i32, stage: &mut Stage) {
        self.blocks[block].height -= amount;
        let id = self.blocks[block].platform;
        let from = platform(stage.world, id).rect;
        let lift = if stage.delta == 0.0 {
            0.0
        } else {
            amount as f32 / stage.delta
        };
        // The player is not one of the world's actors, so nobody is crushed.
        let crushed = stage
            .world
            .move_platform(id, Axis::Y, amount as f32, lift, &mut []);
        debug_assert!(crushed.is_empty());
        let platform = platform(stage.world, id);
        if !platform.collidable {
            return;
        }
        let lift = vec2(platform.lift_speed[0], platform.lift_speed[1]);
        // It must not get in the way of a player it moves.
        platform.collidable = false;
        if let Some(player) = stage
            .player
            .as_deref_mut()
            .filter(|player| player.state() != State::Dead)
        {
            let world = &mut Solids(stage.world);
            player.solid_moved(world, stage.input, to_player(from), (0, amount), lift);
        }
        self::platform(stage.world, id).collidable = true;
    }

    fn enable_fixtures(&mut self, block: usize, enabled: bool) {
        let block = &self.blocks[block];
        self.effects.push(Effect::FixturesEnabled {
            platform: block.platform,
            enabled,
            color: if enabled {
                block.color()
            } else {
                block.pressed_color()
            },
        });
    }

    fn refresh_visuals(&mut self, block: usize, stage: &mut Stage) {
        let player = stage
            .player
            .as_deref()
            .filter(|player| player.state() != State::Dead);
        self.refresh_depth(block, stage.world, player);
        if let Some(group) = self
            .groups
            .iter_mut()
            .find(|group| group.members[0] == block)
        {
            let wobble = |share: f32, softness: f32| {
                add(
                    1.0,
                    product(group.wiggler.value, share) * f64::from(softness),
                )
            };
            group.scale = (
                wobble(0.05, group.softness.0),
                wobble(0.15, group.softness.1),
            );
        }
    }

    /// Puts a solid block in front of the player, unless they are under it.
    fn refresh_depth(&mut self, block: usize, world: &mut solids::World, player: Option<&Player>) {
        let platform = platform(world, self.blocks[block].platform);
        let depth = if !platform.collidable {
            8990
        } else if player.is_some_and(|player| {
            player_area(self.flight.as_ref(), player).y >= platform.rect.bottom() - 1
        }) {
            10
        } else {
            -10
        };
        if self.blocks[block].depth != depth {
            self.orders += 1;
            self.blocks[block].depth = depth;
            self.blocks[block].order = self.orders;
        }
    }

    // Walls

    fn raise_wall(&mut self, platform: PlatformId) {
        self.barriers.push(Barrier {
            platform,
            is_up: false,
        });
    }

    fn lower_wall(&mut self, world: &mut solids::World, id: PlatformId) {
        self.barriers.retain(|barrier| barrier.platform != id);
        platform(world, id).collidable = false;
    }

    fn update_barriers(&mut self, stage: &mut Stage) {
        let hitbox = stage.player().map(|player| to_solids(player.hitbox()));
        self.barriers.retain(|barrier| {
            if !barrier.is_up {
                return true;
            }
            let platform = platform(stage.world, barrier.platform);
            platform.collidable = hitbox.is_none_or(|hitbox| !platform.rect.overlaps(hitbox));
            platform.collidable
        });
    }

    // The cassette

    fn touch_cassette(&mut self, stage: &mut Stage) {
        let Some(cassette) = &mut self.cassette else {
            return;
        };
        let area = pickup_area(cassette.position);
        let Some(player) = stage
            .player()
            .filter(|player| area.overlaps(to_solids(player.hurtbox())))
        else {
            return;
        };
        if cassette.is_collected() {
            return;
        }
        player.stamina = player::MAX_STAMINA;
        cassette.step = CassetteStep::Start;
        let position = cassette.position;
        self.sound("event:/game/general/cassette_get", Some(position));
        self.effects.push(Effect::Freeze(0.1));
    }

    fn update_cassette(&mut self, stage: &mut Stage) {
        let Some(mut cassette) = self.cassette.take() else {
            return;
        };
        let delta = stage.delta;
        let zooms_back = cassette.zoom_back;
        cassette.animation.update(delta);
        if cassette.wiggler.is_active {
            cassette.wiggler.update(delta);
            let scale = add(1.0, product(cassette.wiggler.value, 0.25));
            cassette.scale = Point { x: scale, y: scale };
        }
        let step = f64::from(PI * 2.0) * f64::from(0.5_f32) * f64::from(delta);
        cassette.hover = add(cassette.hover, step) % (PI * 8.0);

        if cassette.wait > 0.0 {
            cassette.wait -= delta;
        } else if self.run_cassette(&mut cassette, stage) {
            return;
        }
        if let (Some(progress), Some(zoom)) = (zooms_back, &mut self.zoom) {
            // -1 stands for not started: the first step does not count time.
            let progress = if progress < 0.0 {
                0.0
            } else {
                add(progress, quotient(delta, 0.25 - 0.05))
            };
            if progress < 1.0 {
                cassette.zoom_back = Some(progress);
                zoom.scale = lerp(2.0, 1.0, sine_in_out(progress));
            } else {
                cassette.zoom_back = None;
                self.zoom = None;
            }
        }
        self.cassette = Some(cassette);
    }

    /// Runs the scene up to where it waits for the next tick. Returns whether
    /// it is over.
    fn run_cassette(&mut self, cassette: &mut Cassette, stage: &mut Stage) -> bool {
        use CassetteStep as Step;
        let delta = stage.delta;
        match cassette.step {
            Step::Waiting => {}
            Step::Start => {
                self.can_pause = false;
                self.is_frozen = true;
                let end = cassette.path.map_or(cassette.position, |(_, end)| end);
                let respawn = nearest(&self.spawns, end).unwrap_or(end);
                stage.save.collect_cassette((respawn.x, respawn.y));
                if self.beat.is_some() {
                    self.stop_blocks();
                }
                self.effects.extend([Effect::Shake, Effect::Flash]);

                let at = cassette.position;
                let room = self.room;
                let camera = Point {
                    x: clamp(
                        at.x - VIEW_CENTRE.x,
                        (room.x - 64) as f32,
                        (room.right() + 64) as f32 - VIEW.x,
                    ),
                    y: clamp(
                        at.y - VIEW_CENTRE.y,
                        (room.y - 32) as f32,
                        (room.bottom() + 32) as f32 - VIEW.y,
                    ),
                };
                (cassette.camera_from, cassette.camera_to) = (stage.camera, camera);
                self.effects.push(Effect::Camera(camera));
                self.zoom = Some(Zoom {
                    scale: 2.0,
                    focus: Point {
                        x: clamp(at.x - camera.x, 60.0, 260.0),
                        y: clamp(at.y - camera.y, 60.0, 120.0),
                    },
                });
                cassette.animation = Animation::new(&CASSETTE_SPIN);
                cassette.animation.rate = add(2.0, product(delta, 4.0));
                cassette.step = Step::Spin(0.0);
            }
            Step::Spin(time) => {
                let time = time + delta;
                if time < 1.5 {
                    cassette.animation.rate = add(cassette.animation.rate, product(delta, 4.0));
                    cassette.step = Step::Spin(time);
                } else {
                    cassette.animation.rate = 0.0;
                    (cassette.animation.index, cassette.animation.timer) = (0, 0.0);
                    cassette.wiggler.start();
                    cassette.scale = Point { x: 1.25, y: 1.25 };
                    cassette.wait = 0.25;
                    cassette.step = Step::StartRise;
                }
            }
            Step::StartRise => {
                cassette.rise_from = cassette.position;
                cassette.rise_to = Point {
                    x: cassette.position.x,
                    y: stage.camera.y.floor() - 16.0,
                };
                cassette.scale = Point { x: 1.0, y: 1.0 };
                cassette.step = Step::Rise(0.0);
            }
            Step::Rise(progress) => {
                let progress = add(progress, quotient(delta, 0.4));
                if progress < 1.0 {
                    cassette.scale = Point {
                        x: lerp(1.0, 0.1, progress),
                        y: lerp(1.0, 3.0, progress),
                    };
                    let eased = cube_in(progress);
                    cassette.position = lerp_point(cassette.rise_from, cassette.rise_to, eased);
                    cassette.step = Step::Rise(progress);
                } else {
                    cassette.visible = false;
                    self.start_voice(
                        Voice::Preview,
                        "event:/game/general/cassette_preview",
                        None,
                        Some(("remix", self.area.id as f32)),
                    );
                    self.notice = Some(Notice::default());
                    cassette.step = Step::NoticeIn;
                }
            }
            Step::NoticeIn => {
                let notice = self.notice.get_or_insert_default();
                notice.alpha = add(notice.alpha, quotient(delta, 0.5));
                if notice.alpha >= 1.0 {
                    notice.alpha = 1.0;
                    cassette.wait = 1.5;
                    cassette.step = Step::NoticeShown;
                }
            }
            Step::NoticeShown => {
                self.notice.get_or_insert_default().waiting = true;
                cassette.step = Step::Confirm;
            }
            Step::Confirm => {
                if stage.menu.confirm {
                    self.effects.push(Effect::VoiceSet {
                        voice: Voice::Preview,
                        parameter: "end",
                        value: 1.0,
                    });
                    cassette.step = Step::NoticeOut;
                }
            }
            Step::NoticeOut => {
                let notice = self.notice.get_or_insert_default();
                notice.waiting = false;
                notice.alpha = add(notice.alpha, -quotient(delta, 0.5));
                if notice.alpha <= 0.0 {
                    self.notice = None;
                    cassette.step = Step::StartReturn;
                }
            }
            Step::StartReturn => {
                cassette.zoom_back = Some(-1.0);
                self.effects.push(Effect::Camera(cassette.camera_to));
                cassette.step = Step::Return(0.0);
            }
            Step::Return(progress) => {
                let progress = add(progress, quotient(delta, 0.25));
                if progress < 1.0 {
                    let (from, to) = (cassette.camera_to, cassette.camera_from);
                    let camera = lerp_point(from, to, sine_in_out(progress));
                    self.effects.push(Effect::Camera(camera));
                    cassette.step = Step::Return(progress);
                } else {
                    self.start_flight(cassette, stage);
                    self.effects.push(Effect::LavaLeaves);
                    self.is_frozen = false;
                    cassette.wait = 0.25;
                    cassette.step = Step::Finish;
                }
            }
            Step::Finish => {
                self.drop_beat();
                self.stop_voice(Voice::Preview);
                self.can_pause = true;
                self.zoom = None;
                return true;
            }
        }
        false
    }

    fn start_flight(&mut self, cassette: &Cassette, stage: &mut Stage) {
        let (Some((control, end)), Some(player)) = (cassette.path, stage.player()) else {
            return;
        };
        let (x, y) = player.position();
        let from = vec2(x as f32, y as f32);
        player.begin_bubble_return();
        self.flight = Some(Flight {
            position: Point {
                x: from.x,
                y: from.y,
            },
            snaps_camera: false,
            from,
            control: vec2(control.x, control.y),
            to: vec2(end.x, end.y),
            progress: 0.0,
            step: FlightStep::Start,
            wait: 0.0,
        });
        let middle = Point {
            x: stage.camera.x + VIEW_CENTRE.x,
            y: stage.camera.y + VIEW_CENTRE.y,
        };
        self.sound("event:/game/general/cassette_bubblereturn", Some(middle));
    }

    /// Moves the player along the bubble's path, in place of their own update.
    /// The view follows [`Flight::position`].
    pub fn fly(&mut self, stage: &mut Stage) {
        let (Some(flight), Some(player)) = (&mut self.flight, stage.player.as_deref_mut()) else {
            return;
        };
        // The player still turns with the keys. `PlayerInput` only shows these
        // through the dash aim, which on a stick starts a little sooner.
        match stage.input.dash_aim(player.facing).x {
            x if x > 0.0 => player.facing = player::Facing::Right,
            x if x < 0.0 => player.facing = player::Facing::Left,
            _ => {}
        }
        // Whatever ground they pass refills them.
        let area = player_area(Some(flight), player);
        if stage.world.ground_below(area, 1, true).is_some() {
            player.stamina = player::MAX_STAMINA;
            if player.inventory.refills {
                player.refill_dash();
            }
        }
        flight.snaps_camera = false;
        if flight.wait > 0.0 {
            flight.wait -= stage.delta;
            return;
        }
        match flight.step {
            FlightStep::Start => {
                self.can_retry = false;
                self.veil.show(0.5);
                // The player still moves before the dark does in this tick.
                self.veil.update();
                flight.wait = 0.4;
                flight.step = FlightStep::Move;
            }
            FlightStep::Move if flight.progress < 1.0 => {
                let step = product(1.6, stage.delta) as f32;
                flight.progress = approach(flight.progress, 1.0, step);
                flight.position = flight.point_at(sine_in_out(flight.progress));
                flight.snaps_camera = true;
            }
            FlightStep::Move => {
                flight.position = Point {
                    x: flight.to.x,
                    y: flight.to.y,
                };
                flight.wait = 0.2;
                flight.step = FlightStep::Land;
            }
            FlightStep::Land => {
                self.can_retry = true;
                self.veil.hide();
                player.end_bubble_return();
                self.flight = None;
                return;
            }
        }
        let Point { x, y } = flight.position;
        player.set_position((x.round() as i32, y.round() as i32));
    }

    // The satellite

    fn add_satellite(&mut self, position: Point, birds: Point, heart: Point, save: &SaveData) {
        let session = save.session();
        let is_solved = session.flag(SATELLITE_FLAG);
        let is_enabled = !session.heart_gem && !is_solved;
        let mut satellite = Satellite {
            position,
            // White, until the first tick turns it off.
            light: Some([0xff; 3]),
            noise: Animation::new(&SCREEN_NOISE),
            is_enabled,
            outlasts_freeze: false,
            dashes: Vec::new(),
            pulse: PulseStep::Rest,
            pulse_wait: 0.0,
            thrust: None,
            unlock: None,
            unlock_wait: 0.0,
            birds: Vec::new(),
            order: Vec::new(),
            birds_at: to_vector(birds),
            heart_at: to_vector(heart),
            random: Random(0x5A7E_1117),
        };
        if is_enabled {
            let home = satellite.birds_at;
            satellite.order = (0..CODE_BIRDS.len()).collect();
            satellite.birds = CODE_BIRDS
                .map(|place| CodeBird {
                    position: home,
                    color: CODE_LIGHTS[place].0,
                    scale: Point { x: 1.0, y: 1.0 },
                    heart_scale: 0.0,
                    home,
                    dash: unit(vec2(CODE[place].0 as f32, CODE[place].1 as f32)),
                    speed: Vec2::ZERO,
                    time: satellite.random.next(),
                    bob: 0.0,
                    step: BirdStep::Settle,
                    wait: 0.0,
                    animation: Animation::new(&CODE_BIRD_FLY),
                })
                .into();
            let event = "event:/game/01_forsaken_city/birdbros_fly_loop";
            self.start_voice(Voice::Birds, event, Some(birds), None);
        } else {
            self.start_static(satellite.computer());
        }
        self.satellite = Some(satellite);
        if is_solved {
            self.spawn_heart(heart, save);
        }
    }

    fn start_static(&mut self, at: Point) {
        let event = "event:/game/01_forsaken_city/console_static_loop";
        self.start_voice(Voice::Static, event, Some(at), None);
    }

    /// Enters a dash into the codes of the satellite and the statue. Call it for
    /// every [`crate::player::Event::Dashed`], with the top left of the view.
    /// The satellite only listens while the view has its heart's place well
    /// inside the left edge. The statue answers with a sound.
    #[must_use]
    pub fn player_dashed(
        &mut self,
        direction: Vec2,
        camera: Point,
        session: &mut Session,
    ) -> Option<DashSound> {
        if let Some(satellite) = &mut self.satellite {
            note_dash(&mut satellite.dashes, direction);
            let is_in_view = camera.x + 32.0 < satellite.heart_at.x;
            if satellite.dashes == CODE && is_in_view && satellite.is_enabled {
                satellite.unlock = Some(UnlockStep::Start);
            }
        }
        let statue = self.statue.as_mut().filter(|statue| statue.is_enabled)?;
        note_dash(&mut statue.dashes, direction);
        for (index, flag) in TORCH_FLAGS.into_iter().enumerate() {
            // The second torch swaps left and right, the third up and down, and
            // the last both.
            let (across, down) = ([1, -1][index % 2], [1, -1][index / 2]);
            let code = CODE.map(|(x, y)| (x * across, y * down));
            if statue.dashes == code && !session.flag(flag) {
                // From here on it burns even after a death.
                session.set_flag(flag, true);
                statue.torches[index].delay = Some(0.2);
            }
        }
        if TORCH_FLAGS.iter().all(|flag| session.flag(flag)) {
            statue.is_enabled = false;
            statue.step = Some(StatueStep::Start);
        }
        // Clockwise from the left. A dash without a direction has none.
        let number = match statue.dashes.last() {
            Some((-1, 0)) => 1.0,
            Some((-1, -1)) => 2.0,
            Some((0, -1)) => 3.0,
            Some((1, -1)) => 4.0,
            Some((1, 0)) => 5.0,
            Some((1, 1)) => 6.0,
            Some((0, 1)) => 7.0,
            Some((-1, 1)) => 8.0,
            _ => 0.0,
        };
        Some(DashSound {
            event: "event:/game/06_reflection/supersecret_dashflavour",
            parameter: ("dash_direction", number),
        })
    }

    fn update_satellite(&mut self, stage: &mut Stage) {
        let Some(mut satellite) = self.satellite.take() else {
            return;
        };
        let delta = stage.delta;
        if let Some(left) = &mut satellite.thrust {
            *left -= delta;
            if *left <= 0.0 {
                satellite.thrust = None;
                if satellite.is_enabled {
                    let event = "event:/game/01_forsaken_city/birdbros_thrust";
                    self.sound(event, Some(to_point(satellite.birds_at)));
                }
            }
        }
        if satellite.pulse_wait > 0.0 {
            satellite.pulse_wait -= delta;
        } else {
            self.run_pulse(&mut satellite);
        }
        satellite.noise.update(delta);
        if satellite.unlock_wait > 0.0 {
            satellite.unlock_wait -= delta;
        } else {
            satellite.unlock = satellite
                .unlock
                .and_then(|step| self.run_unlock(step, &mut satellite, stage));
        }
        for bird in &mut satellite.birds {
            bird.update(&mut satellite.random, delta);
        }
        self.satellite = Some(satellite);
    }

    /// Shows the code in lights, then lets the birds show it, over and over.
    fn run_pulse(&mut self, satellite: &mut Satellite) {
        match satellite.pulse {
            PulseStep::On(place) if place < CODE.len() && satellite.is_enabled => {
                let (color, event) = CODE_LIGHTS[place];
                satellite.light = Some(color);
                self.sound(event, Some(satellite.computer()));
                satellite.pulse_wait = 0.5;
                satellite.pulse = PulseStep::Off(place);
            }
            PulseStep::Off(place) => {
                satellite.light = None;
                let event = if place + 1 < CODE.len() {
                    "event:/game/01_forsaken_city/console_static_short"
                } else {
                    "event:/game/01_forsaken_city/console_static_long"
                };
                self.sound(event, Some(satellite.computer()));
                satellite.pulse_wait = 0.2;
                satellite.pulse = PulseStep::On(place + 1);
            }
            PulseStep::On(_) => {
                satellite.thrust = Some(1.1);
                for last in (1..satellite.order.len()).rev() {
                    let other = satellite.random.below(last + 1);
                    satellite.order.swap(last, other);
                }
                satellite.pulse = PulseStep::Send(0);
                self.run_pulse(satellite);
            }
            PulseStep::Send(turn) if turn < satellite.order.len() && satellite.is_enabled => {
                let bird = satellite.order[turn];
                satellite.birds[bird].start(BirdStep::Brake(0.25));
                satellite.pulse_wait = 0.02;
                satellite.pulse = PulseStep::Send(turn + 1);
            }
            PulseStep::Rest | PulseStep::Send(_) if satellite.is_enabled => {
                satellite.light = None;
                satellite.pulse_wait = 2.0;
                satellite.pulse = PulseStep::On(0);
            }
            PulseStep::Rest | PulseStep::Send(_) | PulseStep::Over => {
                satellite.light = None;
                satellite.pulse = PulseStep::Over;
            }
        }
    }

    /// Runs the scene up to where it waits for the next tick. Returns what
    /// comes then.
    fn run_unlock(
        &mut self,
        step: UnlockStep,
        satellite: &mut Satellite,
        stage: &mut Stage,
    ) -> Option<UnlockStep> {
        use UnlockStep as Step;
        let next = match step {
            Step::Start => {
                // From here on the heart is there even after a death.
                stage.save.session_mut().set_flag(SATELLITE_FLAG, true);
                let event = "event:/game/01_forsaken_city/birdbros_finish";
                self.sound(event, Some(to_point(satellite.birds_at)));
                self.start_static(satellite.computer());
                satellite.is_enabled = false;
                satellite.unlock_wait = 0.25;
                Step::Clear
            }
            // The original clears the ripples off the screen here.
            Step::Clear => Step::Freeze,
            Step::Freeze => {
                self.stop_voice(Voice::Birds);
                self.is_frozen = true;
                satellite.outlasts_freeze = true;
                for bird in &mut satellite.birds {
                    let color = bird.color;
                    bird.start(BirdStep::Transform { color, time: 0.0 });
                }
                return self.run_unlock(Step::Gather(0.0), satellite, stage);
            }
            Step::Gather(time) if time < 1.0 => Step::Gather(add(time, quotient(stage.delta, 3.0))),
            Step::Gather(_) => {
                satellite.unlock_wait = 0.25;
                Step::Hatch
            }
            Step::Hatch => {
                satellite.birds.clear();
                self.spawn_heart(to_point(satellite.birds_at), stage.save);
                Step::Wobble
            }
            Step::Wobble => {
                if let Some(heart) = &mut self.heart {
                    heart.scale.start();
                }
                satellite.unlock_wait = 0.85;
                Step::Lift
            }
            Step::Lift => Step::Carry(0.0),
            Step::Carry(time) => {
                let (from, to) = (satellite.birds_at, satellite.heart_at);
                let control = (from + to) * 0.5 + vec2(0.0, -64.0);
                if let Some(heart) = &mut self.heart {
                    heart.position = along_curve(from, control, to, cube_in_out(time));
                }
                let time = time + stage.delta;
                if time < 1.0 {
                    Step::Carry(time)
                } else {
                    satellite.unlock_wait = 0.5;
                    Step::Release
                }
            }
            Step::Release => {
                self.is_frozen = false;
                return None;
            }
        };
        Some(next)
    }

    // The statue

    fn add_statue(&mut self, position: Point, torches: [Point; 4], gems: Point, save: &SaveData) {
        let session = save.session();
        let mut statue = Statue {
            position,
            torches: torches.map(|position| Torch {
                position,
                delay: None,
                flame: None,
            }),
            heart_scale: None,
            orbs: Vec::new(),
            gems_at: gems,
            is_enabled: !session.heart_gem,
            dashes: Vec::new(),
            step: None,
            wait: 0.0,
            random: Random(0x5A7E_1117),
        };
        for (torch, flag) in statue.torches.iter_mut().zip(TORCH_FLAGS) {
            if session.flag(flag) {
                torch.light(&mut statue.random);
            }
        }
        // It may have been solved before a death or in a continued save.
        if statue.is_enabled && statue.torches.iter().all(Torch::is_lit) {
            statue.is_enabled = false;
            self.spawn_heart(statue.heart_place(), save);
        }
        self.statue = Some(statue);
    }

    fn update_statue(&mut self, stage: &mut Stage) {
        const SOUNDS: [&str; 4] = [
            "event:/game/06_reflection/supersecret_torch_1",
            "event:/game/06_reflection/supersecret_torch_2",
            "event:/game/06_reflection/supersecret_torch_3",
            "event:/game/06_reflection/supersecret_torch_4",
        ];
        let Some(mut statue) = self.statue.take() else {
            return;
        };
        let heart = to_vector(statue.heart_place());
        let random = &mut statue.random;
        statue.orbs.retain_mut(|orb| orb.update(heart, random));
        if statue.wait > 0.0 {
            statue.wait -= stage.delta;
        } else {
            statue.step = statue
                .step
                .and_then(|step| self.run_statue(step, &mut statue, stage));
        }
        for (torch, event) in statue.torches.iter_mut().zip(SOUNDS) {
            if let Some(flame) = &mut torch.flame {
                flame.update(stage.delta);
            }
            if let Some(delay) = &mut torch.delay {
                *delay -= stage.delta;
                if *delay <= 0.0 {
                    torch.delay = None;
                    self.sound(event, Some(torch.position));
                    torch.light(&mut statue.random);
                }
            }
        }
        self.statue = Some(statue);
    }

    /// Runs the scene up to where it waits for the next tick. Returns what
    /// comes then.
    fn run_statue(
        &mut self,
        step: StatueStep,
        statue: &mut Statue,
        stage: &Stage,
    ) -> Option<StatueStep> {
        use StatueStep as Step;
        let next = match step {
            Step::Start => {
                statue.wait = 0.533;
                Step::Send(0)
            }
            Step::Send(count) if count < 20 => {
                if count == 0 {
                    self.sound("event:/game/06_reflection/supersecret_heartappear", None);
                    statue.heart_scale = Some(0.0);
                }
                let from = to_vector(statue.position) + vec2(0.0, -20.0);
                statue.orbs.push(Orb::new(from, &mut statue.random));
                Step::Send(count + 1)
            }
            Step::Send(_) => {
                statue.wait = 0.8;
                Step::Grow(0.0)
            }
            Step::Grow(scale) if scale < 1.0 => {
                statue.heart_scale = Some(scale);
                self.effects.push(Effect::Shake);
                Step::Grow(add(scale, quotient(stage.delta, 0.6)))
            }
            Step::Grow(_) => {
                statue.orbs.clear();
                statue.heart_scale = None;
                self.effects.push(Effect::Flash);
                self.spawn_heart(statue.heart_place(), stage.save);
                return None;
            }
        };
        Some(next)
    }

    // Hearts

    fn touch_heart(&mut self, stage: &mut Stage) {
        let Some(mut heart) = self.heart.take() else {
            return;
        };
        self.meet_heart(&mut heart, stage);
        self.heart = Some(heart);
    }

    fn meet_heart(&mut self, heart: &mut Heart, stage: &mut Stage) {
        let Some(player) = stage
            .player
            .as_deref_mut()
            .filter(|player| player.state() != State::Dead)
            .filter(|player| is_on_heart(heart.position, to_solids(player.hurtbox())))
        else {
            return;
        };
        if heart.is_collected() || heart.is_new || self.is_frozen {
            return;
        }
        if player.is_dash_attacking() {
            heart.step = HeartStep::Start;
            if let Some(entity) = &heart.entity {
                stage.triggers.collect_heart(entity);
            }
            return;
        }
        if heart.bounce_delay <= 0.0 {
            let event = if heart.fake {
                "event:/new_content/game/10_farewell/fakeheart_bounce"
            } else {
                "event:/game/general/crystalheart_bounce"
            };
            self.sound(event, Some(heart.position));
            heart.bounce_delay = 0.1;
        }
        let centre = vec2(heart.position.x, heart.position.y);
        let away = player.touch(|player| {
            player.point_bounce(&mut Solids(stage.world), centre);
            let from = player.center();
            vec2(centre.x - from.x, centre.y - from.y)
        });
        heart.push.start();
        heart.scale.start();
        heart.push_direction = if away == Vec2::ZERO {
            vec2(0.0, 1.0)
        } else {
            unit(away)
        };
    }

    pub(crate) fn burst_heart(&mut self, from: Point, to: Option<Point>) {
        self.orb_target = to.map(to_vector);
        self.heart_orbs = (0..10)
            .map(|_| Orb::new(to_vector(from), &mut self.orb_random))
            .collect();
    }

    pub(crate) fn advance_orbs(&mut self, player: Vec2) {
        let target = self.orb_target.unwrap_or(player);
        self.heart_orbs.retain_mut(|orb| orb.update(target, &mut self.orb_random));
    }

    fn update_heart(&mut self, stage: &mut Stage) {
        let Some(mut heart) = self.heart.take_if(|heart| !heart.is_new) else {
            return;
        };
        let delta = stage.delta;
        heart.bounce_delay -= delta;
        heart.time += delta;
        let bob = product(product(heart.time, 2.0).sin() as f32, 2.0) as f32;
        let push = heart.push_direction * heart.push.value * -8.0;
        heart.offset = Point {
            x: push.x,
            y: bob + push.y,
        };
        if heart.is_collected() && stage.player().is_none() {
            self.end_heart(&heart, stage);
            // The original's scene takes one more step, which may start to slow
            // the game again. The respawn undoes that.
            if matches!(heart.step, HeartStep::Burst | HeartStep::Slow(_)) {
                self.run_heart(&mut heart, stage);
            }
            return;
        }
        if heart.animation.update(delta) && heart.visible {
            let event = if heart.fake {
                "event:/new_content/game/10_farewell/fakeheart_pulse"
            } else {
                "event:/game/general/crystalheart_pulse"
            };
            self.sound(event, Some(heart.position));
            heart.scale.start();
        }
        heart.scale.update(delta);
        heart.push.update(delta);

        // The poem lies behind the heart, and so goes first. What the scene
        // brings in this tick has to wait for the next.
        if let Some(poem) = &mut self.poem {
            poem.animation.update(delta);
        }
        let has_bird = self.bird.is_some();
        // The scene runs on real time, as it slows the game's own.
        let is_over = if heart.wait > 0.0 {
            heart.wait -= DELTA;
            false
        } else {
            self.run_heart(&mut heart, stage)
        };
        if has_bird
            && let Some(bird) = &mut self.bird
            && bird.animation.update(DELTA)
        {
            let position = bird.position;
            self.sound(WING_FLAP, Some(position));
        }
        if !is_over {
            self.heart = Some(heart);
        }
    }

    /// Runs the scene up to where it waits for the next tick. Returns whether
    /// it is over.
    fn run_heart(&mut self, heart: &mut Heart, stage: &mut Stage) -> bool {
        use HeartStep as Step;
        let completes = !heart.fake && (self.area.mode != AreaMode::Normal || self.area.id == CORE);
        match heart.step {
            Step::Waiting | Step::Finished => {}
            Step::Vanish => {
                self.release_camera(heart);
                return true;
            }
            Step::Start => {
                if !heart.fake {
                    self.can_retry = false;
                }
                if completes || heart.fake {
                    self.effects.push(Effect::Silence);
                }
                if completes {
                    self.effects.push(Effect::CollectFollowers);
                }
                let event = match self.area.mode {
                    _ if heart.fake => "event:/new_content/game/10_farewell/fakeheart_get",
                    AreaMode::Normal => "event:/game/general/crystalheart_blue_get",
                    AreaMode::BSide => "event:/game/general/crystalheart_red_get",
                    AreaMode::CSide => "event:/game/general/crystalheart_gold_get",
                };
                self.start_voice(Voice::Heart, event, Some(heart.position), None);
                for wall in heart.walls {
                    self.raise_wall(wall);
                }
                heart.white = true;
                heart.step = Step::Freeze;
            }
            Step::Freeze => {
                self.effects.push(Effect::Freeze(0.2));
                heart.step = Step::Burst;
            }
            Step::Burst => {
                self.effects.extend([
                    Effect::Orbs {
                        from: heart.position,
                        to: None,
                    },
                    Effect::Shake,
                    Effect::Flash,
                ]);
                self.veil.show(1.0);
                heart.visible = false;
                self.time_rate = approach(0.5, 0.0, DELTA * 0.25);
                heart.step = Step::Slow(0.0);
            }
            Step::Slow(time) => {
                let time = time + DELTA;
                if time < 2.0 {
                    self.time_rate = approach(self.time_rate, 0.0, DELTA * 0.25);
                    heart.step = Step::Slow(time);
                } else {
                    heart.step = Step::ShowPoem;
                }
            }
            Step::ShowPoem => {
                self.time_rate = 1.0;
                self.is_frozen = true;
                if !heart.fake {
                    stage.save.collect_heart_gem();
                    if completes {
                        self.effects.push(Effect::AreaCompleted);
                    }
                }
                let line = CHAPTERS[self.area.id]
                    .mode(self.area.mode)
                    .and_then(|mode| mode.poem_id);
                let is_bright = heart.fake || self.area.mode == AreaMode::CSide;
                self.poem = Some(Poem {
                    text: line.map(|line| format!("poem_{line}")),
                    heart: if heart.fake {
                        3
                    } else {
                        self.area.mode as usize
                    },
                    heart_alpha: if is_bright { 1.0 } else { 0.6 },
                    alpha: 0.0,
                    text_alpha: 1.0,
                    offset: Point::default(),
                    shake: 0.0,
                    animation: Animation::new(&POEM_SPIN),
                });
                heart.step = Step::PoemIn(0.0);
            }
            Step::PoemIn(time) => {
                let time = time + DELTA;
                if time < 1.0 {
                    self.fade_poem(cube_out(time));
                    heart.step = Step::PoemIn(time);
                } else if heart.fake {
                    heart.step = Step::Fake(FakeStep::Start);
                } else {
                    heart.step = Step::Confirm;
                    return self.run_heart(heart, stage);
                }
            }
            Step::Confirm => {
                if !stage.menu.confirm && !stage.menu.cancel {
                    return false;
                }
                self.end_heart_sound();
                if completes {
                    self.effects.push(Effect::FadeOut(3.25));
                    heart.wait = 3.25;
                    heart.step = Step::Finish;
                } else {
                    self.veil.hide();
                    self.fade_poem(1.0);
                    heart.step = Step::PoemOut(0.0);
                }
            }
            Step::PoemOut(time) => {
                let time = add(time, product(DELTA, 2.0));
                if time < 1.0 {
                    self.fade_poem(cube_in(1.0 - time));
                    heart.step = Step::PoemOut(time);
                } else {
                    // The sound has been told to end, and may ring on.
                    self.voices.retain(|voice| *voice != Voice::Heart);
                    self.end_heart(heart, stage);
                    return true;
                }
            }
            Step::Finish => {
                self.can_pause = false;
                self.effects.push(Effect::ChapterFinished);
                heart.step = Step::Finished;
            }
            Step::Fake(step) => return self.run_fake_heart(step, heart, stage),
        }
        false
    }

    fn fade_poem(&mut self, alpha: f32) {
        if let Some(poem) = &mut self.poem {
            poem.alpha = alpha;
        }
    }

    fn end_heart_sound(&mut self) {
        self.effects.push(Effect::VoiceSet {
            voice: Voice::Heart,
            parameter: "end",
            value: 1.0,
        });
    }

    /// Gives the level back, after the poem or a death on the way to it.
    fn end_heart(&mut self, heart: &Heart, stage: &mut Stage) {
        self.is_frozen = false;
        self.can_retry = true;
        self.veil.hide();
        self.time_rate = 1.0;
        self.poem = None;
        for wall in heart.walls {
            self.lower_wall(stage.world, wall);
        }
    }

    fn release_camera(&mut self, heart: &Heart) {
        let area = pickup_area(heart.position);
        self.effects.push(Effect::CameraTargetOff(area));
    }

    fn run_fake_heart(&mut self, step: FakeStep, heart: &mut Heart, stage: &mut Stage) -> bool {
        use FakeStep as Step;
        /// The offset of the poem in a pan, for each pixel of the view.
        const POEM_PAN: f32 = 64.0 * 8.0;
        let next = match step {
            Step::Start => {
                let camera = stage.camera;
                (heart.pan_from, heart.pan_to) = (
                    camera,
                    Point {
                        x: camera.x - 64.0,
                        ..camera
                    },
                );
                let y = stage
                    .player()
                    .map_or(heart.position.y, |player| player.position().1 as f32);
                let y = y - 20.0;
                heart.bird_path = (
                    Point {
                        x: heart.pan_to.x - 16.0,
                        y,
                    },
                    Point {
                        x: camera.x + VIEW.x + 16.0,
                        y,
                    },
                );
                heart.wait = 2.0;
                Step::Glitch { again: false }
            }
            Step::Glitch { again } => {
                self.glitch = approach(0.75, 0.0, DELTA * 4.0);
                self.effects.push(Effect::Shake);
                Step::GlitchFade { again }
            }
            Step::GlitchFade { again } => {
                if self.glitch > 0.0 {
                    self.glitch = approach(self.glitch, 0.0, DELTA * 4.0);
                    self.effects.push(Effect::Shake);
                    step
                } else if again {
                    heart.wait = 0.4;
                    Step::StartPan
                } else {
                    heart.wait = 1.1;
                    Step::Glitch { again: true }
                }
            }
            Step::StartPan => {
                self.pan(heart.pan_from, heart.pan_to, 0.0, 0.0);
                Step::Pan(0.0)
            }
            Step::Pan(progress) => {
                let progress = add(progress, quotient(DELTA, 2.0));
                if progress < 1.0 {
                    let eased = cube_in_out(progress);
                    self.pan(heart.pan_from, heart.pan_to, eased, POEM_PAN * eased);
                    Step::Pan(progress)
                } else {
                    self.pan(heart.pan_to, heart.pan_from, 0.0, POEM_PAN);
                    self.bird = Some(Bird {
                        position: heart.bird_path.0,
                        animation: Animation::new(&BIRD_FLY),
                    });
                    Step::PanBack(0.0)
                }
            }
            Step::PanBack(progress) => {
                let progress = add(progress, quotient(DELTA, 2.6));
                if progress < 1.0 {
                    let offset = POEM_PAN * cube_in_out(1.0 - progress);
                    let eased = cube_in_out(progress);
                    self.pan(heart.pan_to, heart.pan_from, eased, offset);
                    if progress > 0.1 && progress <= 0.9 {
                        let (start, end) = (f64::from(0.1_f32), f64::from(0.9_f32));
                        let along = ((f64::from(progress) - start) / (end - start)) as f32;
                        let mut at = along_line(heart.bird_path.0, heart.bird_path.1, along);
                        at.y += f64::from(along * 8.0).sin() as f32 * 8.0;
                        if let Some(bird) = &mut self.bird {
                            bird.position = at;
                        }
                    }
                    Step::PanBack(progress)
                } else {
                    self.bird = None;
                    self.is_frozen = false;
                    self.control = Control::Paused;
                    self.time_rate = approach(0.0, 1.0, 0.5 * DELTA);
                    Step::Resume
                }
            }
            Step::Resume => {
                if self.time_rate == 1.0 {
                    Step::Say { last: false }
                } else {
                    self.time_rate = approach(self.time_rate, 1.0, 0.5 * DELTA);
                    step
                }
            }
            Step::Say { last } => {
                self.effects.push(Effect::Say(if last {
                    "CH9_KEEP_GOING"
                } else {
                    "CH9_FAKE_HEART"
                }));
                Step::Listen { last }
            }
            Step::Listen { .. } if stage.menu.text_open => step,
            Step::Listen { last: false } => Step::SongEnds,
            Step::Listen { last: true } => Step::End,
            Step::SongEnds => {
                self.end_heart_sound();
                heart.wait = 0.283;
                Step::TextFade(-1.0)
            }
            Step::TextFade(progress) => {
                // -1 stands for not started: the first step does not count time.
                let progress = if progress < 0.0 {
                    self.veil.hide();
                    0.0
                } else {
                    add(progress, quotient(DELTA, 0.2))
                };
                if let Some(poem) = &mut self.poem {
                    if progress < 1.0 {
                        poem.text_alpha = cube_in(1.0 - progress);
                    } else {
                        poem.animation = Animation::new(&POEM_BREAK);
                        poem.shake += stage.delta;
                    }
                }
                if progress < 1.0 {
                    Step::TextFade(progress)
                } else {
                    Step::Break
                }
            }
            Step::Break => match &mut self.poem {
                Some(poem) if poem.animation.is_running => {
                    poem.shake += stage.delta;
                    step
                }
                _ => {
                    self.poem = None;
                    let camera = stage.camera;
                    self.effects.push(Effect::Orbs {
                        from: Point {
                            x: camera.x + VIEW_CENTRE.x,
                            y: camera.y + VIEW_CENTRE.y,
                        },
                        to: Some(Point {
                            x: camera.x + 160.0,
                            y: camera.y - 64.0,
                        }),
                    });
                    self.effects.push(Effect::Shake);
                    self.glitch = add(0.8, -product(stage.delta, 4.0));
                    Step::BreakGlitch
                }
            },
            Step::BreakGlitch => {
                if self.glitch > 0.0 {
                    self.glitch = add(self.glitch, -product(stage.delta, 4.0));
                    step
                } else {
                    heart.wait = 0.25;
                    Step::Fall
                }
            }
            Step::Fall => {
                self.effects.push(Effect::Music(INTERMISSION));
                self.control = Control::Dummy;
                return self.run_fake_heart(Step::Landing, heart, stage);
            }
            Step::Landing => {
                // The player's own flag is a tick behind.
                let is_falling = stage.player.as_deref().is_some_and(|player| {
                    let hitbox = to_solids(player.hitbox());
                    stage.world.ground_below(hitbox, 1, true).is_none()
                        && hitbox.bottom() < self.room.bottom()
                });
                if is_falling {
                    Step::Landing
                } else {
                    if let Some(player) = stage.player() {
                        player.facing = player::Facing::Right;
                    }
                    heart.wait = 0.5;
                    Step::Landed
                }
            }
            Step::Landed => Step::Say { last: true },
            Step::End => {
                self.finish_fake_heart(heart, stage);
                return true;
            }
        };
        heart.step = HeartStep::Fake(next);
        false
    }

    fn pan(&mut self, from: Point, to: Point, eased: f32, poem_offset: f32) {
        self.effects
            .push(Effect::Camera(along_line(from, to, eased)));
        if let Some(poem) = &mut self.poem {
            poem.offset.x = poem_offset;
        }
    }

    /// Ends the fake heart's scene at once, for the pause menu. The text box
    /// has to close too.
    #[must_use]
    pub fn skip_cutscene(&mut self, stage: &mut Stage) -> Vec<Effect> {
        if self.in_cutscene()
            && let Some(heart) = self.heart.take()
        {
            self.finish_fake_heart(&heart, stage);
        }
        self.take_effects()
    }

    fn finish_fake_heart(&mut self, heart: &Heart, stage: &mut Stage) {
        self.heart_orbs.clear();
        self.glitch = 0.0;
        self.bird = None;
        self.control = Control::Free;
        self.stop_voice(Voice::Heart);
        self.end_heart(heart, stage);
        let session: &mut Session = stage.save.session_mut();
        session.set_flag(FAKE_HEART_FLAG, true);
        self.effects.push(Effect::Music(INTERMISSION));
        if let Some(wall) = heart.fake_wall {
            self.lower_wall(stage.world, wall);
        }
        if let Some(player) = stage
            .player
            .as_deref_mut()
            .filter(|player| player.state() != State::Dead)
        {
            player.dashes = 1;
            player.speed = Vec2::ZERO;
            // Down to the ground, wherever the skip caught them.
            let mut body = to_solids(player.hitbox());
            let from = body.y;
            if stage.world.slide(&mut body, Axis::Y, 200, true).is_some() {
                player.set_remainder(vec2(player.remainder().x, 0.0));
            }
            let (x, y) = player.position();
            player.set_position((x, y + body.y - from));
        }
        self.release_camera(heart);
    }
}

const WING_FLAP: &str = "event:/new_content/game/10_farewell/bird_wingflap";
const INTERMISSION: &str = "event:/new_content/music/lvl10/intermission_heartgroove";

/// The spawn point closest to `to`. The first one wins a tie.
fn nearest(spawns: &[Point], to: Point) -> Option<Point> {
    let distance = |from: &Point| {
        let (x, y) = (from.x - to.x, from.y - to.y);
        x * x + y * y
    };
    spawns
        .iter()
        .copied()
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::maps::Value;
    use crate::save::{MapFacts, SaveStore, Slot, TheoSisterNames};
    use crate::solids::TileMap;
    use std::sync::atomic::{AtomicU32, Ordering};

    const CASSETTE: (&str, [i32; 4], i32) = ("cassette", [100, 100, 0, 0], 0);
    const HEART: (&str, [i32; 4], i32) = ("blackGem", [100, 100, 0, 0], 0);

    /// Reads back a room that holds these entities, each with an area and an
    /// index. Only `maps::load` can make a [`Room`], so this writes a map file.
    fn room(entities: &[(&str, [i32; 4], i32)]) -> Room {
        type Attributes<'a> = Vec<(&'a str, Value)>;
        fn string(out: &mut Vec<u8>, text: &str) {
            out.push(text.len() as u8);
            out.extend(text.as_bytes());
        }
        // Each element as its name, its attributes and the number of children.
        let ints = |values: &[(&'static str, i32)]| -> Attributes {
            let int = |(key, value): &(&'static str, i32)| (*key, Value::Int(*value));
            values.iter().map(int).collect()
        };
        let mut level = ints(&[("x", 0), ("y", 0), ("width", 320), ("height", 184)]);
        level.push(("name", Value::Text("lvl_a".into())));
        let mut elements: Vec<(&str, Attributes, usize)> = vec![
            ("Map", vec![], 1),
            ("levels", vec![], 1),
            ("level", level, 1),
            ("entities", vec![], entities.len() + 2),
            ("player", ints(&[("x", 40), ("y", 160)]), 0),
            ("player", ints(&[("x", 280), ("y", 160)]), 0),
        ];
        for (name, [x, y, width, height], index) in entities {
            let attributes = [
                ("x", *x),
                ("y", *y),
                ("width", *width),
                ("height", *height),
                ("index", *index),
            ];
            let nodes: &[(i32, i32)] = match *name {
                "cassette" => &[(150, 40), (260, 160)],
                SATELLITE => &[(120, 96), (216, 144)],
                STATUE => &[(64, 104), (104, 104), (144, 104), (184, 104), (124, 67)],
                _ => &[],
            };
            elements.push((name, ints(&attributes), nodes.len()));
            for (x, y) in nodes {
                elements.push(("node", ints(&[("x", *x), ("y", *y)]), 0));
            }
        }

        let mut names: Vec<&str> = Vec::new();
        let mut body: Vec<u8> = Vec::new();
        let mut name = |body: &mut Vec<u8>, text| {
            let known = names.iter().position(|name| *name == text);
            let index = known.unwrap_or_else(|| {
                names.push(text);
                names.len() - 1
            });
            body.extend((index as i16).to_le_bytes());
        };
        for (element, attributes, children) in &elements {
            name(&mut body, *element);
            body.push(attributes.len() as u8);
            for (key, value) in attributes {
                name(&mut body, *key);
                match value {
                    Value::Int(value) => {
                        body.push(3);
                        body.extend(value.to_le_bytes());
                    }
                    Value::Text(text) => {
                        body.push(6);
                        string(&mut body, text);
                    }
                    _ => unreachable!("the rooms here only use numbers and text"),
                }
            }
            body.extend((*children as i16).to_le_bytes());
        }
        let mut bytes = Vec::new();
        string(&mut bytes, "CELESTE MAP");
        string(&mut bytes, "test");
        bytes.extend((names.len() as i16).to_le_bytes());
        for name in names {
            string(&mut bytes, name);
        }
        bytes.extend(body);

        static FILES: AtomicU32 = AtomicU32::new(0);
        let number = FILES.fetch_add(1, Ordering::Relaxed);
        let file = format!("strawberry-collectibles-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(file);
        std::fs::write(&path, bytes).unwrap();
        let map = maps::load(&path);
        std::fs::remove_file(&path).unwrap();
        map.unwrap().rooms.remove(0)
    }

    const NAMES: TheoSisterNames = TheoSisterNames {
        usual: "A",
        alternate: "B",
    };

    fn save(mode: AreaMode) -> SaveData {
        let facts = MapFacts {
            start_level: "a",
            strawberries: 0,
        };
        let mut save = SaveData::new("Test", NAMES);
        save.begin_session(AreaKey::new(1, mode), None, facts)
            .unwrap();
        save
    }

    /// A room in play, with a player who stays put unless a test moves them.
    struct Play {
        collectibles: Collectibles,
        world: solids::World,
        player: Player,
        triggers: Triggers,
        save: SaveData,
        menu: Menu,
    }

    impl Play {
        fn new(room: &Room, save: SaveData, beat: Option<Beat>) -> (Play, Vec<Effect>) {
            let mut world = solids::World::new(TileMap::default());
            let mut collectibles = Collectibles::load(room, &save, &mut world, beat, Entry::Spawn);
            let player = Player::new((20, 20), player::Inventory::default());
            let effects = collectibles.begin(&mut world, &player, &save);
            let play = Play {
                triggers: Triggers::load(room, save.session()).unwrap(),
                collectibles,
                world,
                player,
                save,
                menu: Menu::default(),
            };
            (play, effects)
        }

        fn dash(&mut self, (x, y): (i32, i32), camera_x: f32) -> Option<DashSound> {
            let camera = Point {
                x: camera_x,
                y: 0.0,
            };
            let direction = vec2(x as f32, y as f32);
            let session = self.save.session_mut();
            self.collectibles.player_dashed(direction, camera, session)
        }

        fn tick(&mut self) -> Vec<Effect> {
            let input = PlayerInput::default();
            let mut stage = Stage {
                world: &mut self.world,
                player: Some(&mut self.player),
                input: &input,
                triggers: &mut self.triggers,
                save: &mut self.save,
                delta: DELTA * self.collectibles.time_rate(),
                camera: Point::default(),
                menu: self.menu,
            };
            let collectibles = &mut self.collectibles;
            collectibles.update_darkness();
            if collectibles.is_frozen() {
                return collectibles.update_frozen(&mut stage);
            }
            let mut effects = collectibles.before_player(&mut stage);
            if collectibles.control() == Control::Flight {
                collectibles.fly(&mut stage);
            }
            effects.extend(collectibles.touch(&mut stage));
            effects.extend(collectibles.update(&mut stage));
            effects
        }

        /// Ticks until `is_done`, and returns how many it took.
        fn tick_until(&mut self, is_done: impl Fn(&Play) -> bool) -> usize {
            for ticks in 0..2000 {
                if is_done(self) {
                    return ticks;
                }
                self.tick();
            }
            panic!("it never happened");
        }

        fn block(&self, index: usize) -> (bool, i32) {
            let id = self.collectibles.blocks()[index].platform;
            let platform = self.world.platform(id).unwrap();
            (platform.collidable, platform.rect.y)
        }
    }

    #[test]
    fn blocks_take_turns_every_eight_beats_and_warn_one_beat_ahead() {
        let room = room(&[
            ("cassetteBlock", [96, 96, 16, 16], 0),
            ("cassetteBlock", [160, 96, 16, 16], 1),
        ]);
        let (mut play, _) = Play::new(&room, save(AreaMode::Normal), None);
        assert_eq!([play.block(0), play.block(1)], [(false, 98), (true, 96)]);

        // The first tick fetches the song. A beat is ten ticks.
        let warned = play.tick_until(|play| play.block(1) == (true, 97));
        assert!((70..=72).contains(&warned), "{warned}");
        assert_eq!(play.block(0), (false, 97));
        let switched = play.tick_until(|play| play.block(0) == (true, 96));
        assert!((10..=11).contains(&switched), "{switched}");
        assert_eq!(play.block(1), (false, 98));
    }

    #[test]
    fn a_block_lifts_a_player_who_is_barely_in_it_and_waits_for_one_who_is_deep() {
        let room = room(&[("cassetteBlock", [96, 96, 32, 16], 0)]);
        for (feet, solid, end) in [(100, true, 96), (108, false, 108)] {
            let (mut play, _) = Play::new(&room, save(AreaMode::Normal), None);
            play.player.set_position((112, feet));
            for _ in 0..100 {
                play.tick();
            }
            assert_eq!(play.block(0).0, solid);
            assert_eq!(play.player.position(), (112, end));
        }
    }

    #[test]
    fn touching_blocks_of_one_index_share_a_group_and_their_inner_edges() {
        let rects = [
            Rect::new(0, 0, 16, 16),
            Rect::new(16, 0, 16, 16),
            Rect::new(32, 0, 16, 16),
            Rect::new(48, 16, 16, 16),
        ];
        let groups = find_groups(&rects, &[0, 0, 1, 1]);
        assert_eq!(groups, [vec![0, 1], vec![2], vec![3]]);
        let images: Vec<(u32, u32)> = find_tiles(rects[0], &rects[..2])
            .iter()
            .map(|tile| (tile.column, tile.row))
            .collect();
        assert_eq!(images, [(0, 0), (0, 2), (1, 0), (1, 2)]);
    }

    #[test]
    fn the_cassette_is_saved_ends_the_beat_and_carries_the_player_to_its_end() {
        let room = room(&[CASSETTE, ("cassetteBlock", [160, 96, 16, 16], 1)]);
        let (mut play, _) = Play::new(&room, save(AreaMode::Normal), None);
        play.player.set_position((100, 104));
        play.tick_until(|play| play.collectibles.is_frozen());
        assert!(play.save.session().cassette && play.save.areas[1].cassette);
        assert_eq!(play.save.session().respawn_point, Some((280.0, 160.0)));

        play.tick_until(|play| {
            play.collectibles
                .notice()
                .is_some_and(|notice| notice.waiting)
        });
        play.menu.confirm = true;
        play.tick_until(|play| play.collectibles.control() == Control::Flight);
        assert_eq!(play.player.state(), State::CassetteFlight);
        play.tick_until(|play| play.collectibles.control() == Control::Free);
        assert_eq!(play.player.state(), State::Normal);
        assert_eq!(play.player.position(), (260, 160));
        assert!(play.collectibles.beat().is_none() && play.collectibles.can_pause());
        // Only solidity is settled here: the last beats may leave it a pixel off.
        assert!(!play.block(0).0);

        // It is gone for this session and faint in the next.
        let (again, _) = Play::new(&room, play.save, None);
        assert!(again.collectibles.cassette().is_none() && again.collectibles.beat().is_none());
        let mut next = save(AreaMode::Normal);
        next.areas[1].cassette = true;
        let (next, _) = Play::new(&room, next, None);
        assert!(next.collectibles.cassette().unwrap().ghost);
    }

    /// The dark takes a third of a second each way, from the tick in which the
    /// bubble holds the player and until after it has let go of them.
    #[test]
    fn the_dark_behind_a_bubble_comes_and_goes_slowly() {
        let (mut play, _) = Play::new(&room(&[CASSETTE]), save(AreaMode::Normal), None);
        play.player.set_position((100, 104));
        play.menu.confirm = true;
        play.tick_until(|play| play.collectibles.control() == Control::Flight);
        assert_eq!(play.collectibles.darkness(), 0.0);
        for tick in 1..=30 {
            play.tick();
            let expected = 0.5 * (tick as f32 * 0.05).min(1.0);
            let dark = play.collectibles.darkness();
            assert!((dark - expected).abs() < 0.001, "tick {tick}: {dark}");
            assert!(play.collectibles.player_in_front());
        }
        play.tick_until(|play| play.collectibles.control() == Control::Free);
        assert_eq!(play.collectibles.darkness(), 0.5);
        assert!(!play.collectibles.player_in_front());
        assert_eq!(play.tick_until(|play| play.collectibles.darkness() == 0.0), 20);
    }

    #[test]
    fn a_heart_bounces_a_player_who_does_not_dash() {
        let (mut play, _) = Play::new(&room(&[HEART]), save(AreaMode::Normal), None);
        play.player.set_position((90, 104));
        let effects = play.tick();
        let bounce = "event:/game/general/crystalheart_bounce";
        assert!(matches!(&effects[..], [Effect::Sound { event, .. }] if *event == bounce));
        assert!(play.player.speed.x < 0.0);
        assert!(!play.collectibles.heart().unwrap().is_collected());
    }

    #[test]
    fn a_heart_ends_the_chapter_only_on_the_later_sides() {
        for (mode, ends) in [(AreaMode::Normal, false), (AreaMode::BSide, true)] {
            let (mut play, _) = Play::new(&room(&[HEART]), save(mode), None);
            play.collectibles.heart.as_mut().unwrap().step = HeartStep::Start;
            play.tick_until(|play| play.collectibles.is_frozen());
            assert!(play.save.session().heart_gem);
            assert_eq!(play.collectibles.time_rate(), 1.0);
            play.menu.confirm = true;
            let effects: Vec<Effect> = (0..300).flat_map(|_| play.tick()).collect();
            assert_eq!(effects.contains(&Effect::ChapterFinished), ends);
            assert_eq!(play.collectibles.heart().is_some(), ends);
            assert_eq!(play.collectibles.is_frozen(), ends);
        }
    }

    /// Dashes the satellite's code, seen from `camera_x`.
    fn enter_code(play: &mut Play, camera_x: f32) {
        for dash in CODE {
            assert_eq!(play.dash(dash, camera_x), None);
            play.tick();
        }
    }

    #[test]
    fn the_satellite_opens_only_for_its_code_in_view() {
        let room = room(&[(SATELLITE, [208, 72, 0, 0], 0)]);
        let (mut play, _) = Play::new(&room, save(AreaMode::Normal), None);
        enter_code(&mut play, 184.0);
        assert!(!play.save.session().flag(SATELLITE_FLAG));
        // A wrong dash spoils the code. Only the last six count.
        play.dash((1, 0), 0.0);
        for dash in &CODE[1..] {
            play.dash(*dash, 0.0);
        }
        play.tick();
        assert!(!play.save.session().flag(SATELLITE_FLAG));
        enter_code(&mut play, 183.0);
        assert!(play.save.session().flag(SATELLITE_FLAG));
        assert!(play.collectibles.heart().is_none());

        play.tick_until(|play| play.collectibles.is_frozen());
        play.tick_until(|play| !play.collectibles.is_frozen());
        let at = play.collectibles.heart().unwrap().position;
        assert_eq!((at.x.round(), at.y.round()), (216.0, 144.0));
        assert!(play.collectibles.satellite().unwrap().birds().is_empty());
    }

    #[test]
    fn the_satellite_blooms_with_its_code_and_where_the_birds_gather() {
        let room = room(&[(SATELLITE, [208, 72, 0, 0], 0)]);
        let (mut play, _) = Play::new(&room, save(AreaMode::Normal), None);
        let blooms = |play: &Play| -> Vec<(f32, f32, f32, f32)> {
            let satellite = play.collectibles.satellite().unwrap();
            let glows = satellite.glows();
            glows.map(|(at, alpha, radius)| (at.x, at.y, alpha, radius)).collect()
        };
        play.tick();
        assert_eq!(blooms(&play), []);
        // The dish and the screen, for the half second of each colour.
        let flash = [(196.0, 28.0, 1.0, 8.0), (240.0, 92.0, 1.0, 8.0)];
        play.tick_until(|play| play.collectibles.satellite().unwrap().light.is_some());
        assert_eq!(blooms(&play), flash);
        play.tick_until(|play| play.collectibles.satellite().unwrap().light.is_none());
        assert_eq!(blooms(&play), []);

        enter_code(&mut play, 183.0);
        play.tick_until(|play| play.collectibles.is_frozen());
        let gathering = |play: &Play| {
            let blooms = blooms(play);
            let bloom = blooms.iter().find(|bloom| bloom.3 == 32.0);
            bloom.map(|&(x, y, alpha, _)| {
                assert_eq!((x, y), (120.0, 96.0));
                alpha
            })
        };
        let mut last = gathering(&play).unwrap();
        assert!(last > 0.0 && last < 0.01, "{last}");
        // It takes three seconds, and stays while the heart flies.
        for _ in 0..170 {
            play.tick();
            let alpha = gathering(&play).unwrap();
            assert!(alpha > last);
            last = alpha;
        }
        play.tick_until(|play| play.collectibles.heart().is_some());
        assert_eq!(gathering(&play), Some(1.0));
        play.tick_until(|play| !play.collectibles.is_frozen());
        assert_eq!(gathering(&play), None);
    }

    #[test]
    fn a_heart_between_pixels_is_touched_by_all_of_its_box() {
        let hurtbox = Rect::new(1175, -1515, 8, 9);
        let at = |x| Point { x, y: -1520.0 };
        assert!(is_on_heart(at(1167.998), hurtbox));
        assert!(!is_on_heart(at(1167.0), hurtbox));
    }

    /// The code of a torch: as it is, left and right swapped, upside down, both.
    fn torch_code(torch: usize) -> [(i32, i32); 6] {
        let (x, y) = [(1, 1), (-1, 1), (1, -1), (-1, -1)][torch];
        CODE.map(|dash| (dash.0 * x, dash.1 * y))
    }

    #[test]
    fn the_statue_lights_a_torch_for_each_code_and_then_gives_its_heart() {
        let room = room(&[(STATUE, [264, 136, 0, 0], 0)]);
        let (mut play, _) = Play::new(&room, save(AreaMode::Normal), None);
        let lit = |play: &Play| {
            let torches = &play.collectibles.statue().unwrap().torches;
            torches.each_ref().map(Torch::is_lit)
        };
        let numbers = torch_code(0).map(|dash| play.dash(dash, 0.0).unwrap().parameter.1);
        assert_eq!(numbers, [3.0, 1.0, 6.0, 4.0, 1.0, 2.0]);
        // The flag comes at once, the fire a moment later.
        assert!(play.save.session().flag(TORCH_FLAGS[0]) && !lit(&play)[0]);
        play.tick_until(|play| lit(play)[0]);
        // A code with a wrong dash in it does nothing.
        for (place, dash) in torch_code(1).into_iter().enumerate() {
            play.dash(if place == 3 { (0, 1) } else { dash }, 0.0);
        }
        assert!(!play.save.session().flag(TORCH_FLAGS[1]));
        for torch in [3, 1, 2] {
            assert!(play.collectibles.heart().is_none());
            for dash in torch_code(torch) {
                play.dash(dash, 0.0);
            }
        }
        // It listens no more, and the heart is on its way.
        assert_eq!(play.dash((0, -1), 0.0), None);
        let ticks = play.tick_until(|play| play.collectibles.heart().is_some());
        assert!((130..=145).contains(&ticks), "{ticks}");
        assert_eq!(lit(&play), [true; 4]);
        let place = Point { x: 264.0, y: 84.0 };
        assert_eq!(play.collectibles.heart().unwrap().position, place);
        assert!(play.collectibles.statue().unwrap().orbs.is_empty());
    }

    #[test]
    fn the_statues_torches_and_heart_come_back_from_a_save_file() {
        let room = room(&[(STATUE, [264, 136, 0, 0], 0)]);
        let folder = format!("strawberry-statue-{}", std::process::id());
        let store = SaveStore::new(std::env::temp_dir().join(&folder));
        let reload = |mut save: SaveData| {
            store.save(Slot::First, &mut save).unwrap();
            let save = store.load(Slot::First, NAMES).unwrap().unwrap();
            Play::new(&room, save, None).0
        };
        let (mut play, _) = Play::new(&room, save(AreaMode::Normal), None);
        for torch in 0..3 {
            for dash in torch_code(torch) {
                play.dash(dash, 0.0);
            }
        }
        let mut play = reload(play.save);
        let lit = |play: &Play| {
            play.collectibles
                .statue()
                .unwrap()
                .torches
                .each_ref()
                .map(Torch::is_lit)
        };
        assert_eq!(lit(&play), [true, true, true, false]);
        assert!(play.collectibles.heart().is_none());
        // Leaving before the heart is out does not lose it.
        for dash in torch_code(3) {
            play.dash(dash, 0.0);
        }
        let mut play = reload(play.save);
        assert!(play.collectibles.heart().is_some());
        play.collectibles.heart.as_mut().unwrap().step = HeartStep::Start;
        play.tick_until(|play| play.collectibles.is_frozen());
        assert!(play.save.areas[1].modes[0].heart_gem);
        // Once taken it stays away, and the torches burn on.
        let mut play = reload(play.save);
        assert_eq!(lit(&play), [true; 4]);
        assert!(play.collectibles.heart().is_none());
        assert_eq!(play.dash((0, -1), 0.0), None);
        std::fs::remove_dir_all(std::env::temp_dir().join(folder)).unwrap();
    }

    #[test]
    fn a_puzzles_heart_waits_through_reloads_and_is_awarded_once() {
        let room = room(&[(SATELLITE, [208, 72, 0, 0], 0)]);
        let mut solved = save(AreaMode::Normal);
        solved.session_mut().set_flag(SATELLITE_FLAG, true);
        let (mut play, _) = Play::new(&room, solved, None);
        let place = Point { x: 216.0, y: 144.0 };
        assert_eq!(play.collectibles.heart().unwrap().position, place);
        // It is out already, so solving the puzzle again changes nothing.
        play.collectibles.spawn_heart(Point::default(), &play.save);
        assert_eq!(play.collectibles.heart().unwrap().position, place);

        play.collectibles.heart.as_mut().unwrap().step = HeartStep::Start;
        play.tick_until(|play| play.collectibles.is_frozen());
        play.menu.confirm = true;
        play.tick_until(|play| play.collectibles.heart().is_none());
        assert!(play.save.session().heart_gem && play.save.areas[1].modes[0].heart_gem);

        // Neither a reload nor another try brings it back in this session.
        let (mut again, _) = Play::new(&room, play.save, None);
        again.collectibles.spawn_heart(place, &again.save);
        enter_code(&mut again, 0.0);
        assert!(again.collectibles.heart().is_none());

        // The next session has the whole puzzle again, for a ghost.
        let mut next = save(AreaMode::Normal);
        next.areas[1].modes[0].heart_gem = true;
        let (mut next, _) = Play::new(&room, next, None);
        assert_eq!(next.collectibles.satellite().unwrap().birds().len(), 5);
        next.collectibles.spawn_heart(place, &next.save);
        assert!(next.collectibles.heart().unwrap().ghost);
    }

    #[test]
    fn the_beat_goes_on_through_rooms_with_blocks_and_stops_at_one_without() {
        let blocks = room(&[("cassetteBlock", [96, 96, 16, 16], 0)]);
        let (mut play, _) = Play::new(&blocks, save(AreaMode::Normal), None);
        for _ in 0..25 {
            play.tick();
        }
        let position = play.collectibles.beat().unwrap().position();
        let (beat, effects) = play.collectibles.leave();
        assert_eq!(effects, []);
        let (play, effects) = Play::new(&blocks, play.save, beat);
        assert_eq!(play.collectibles.beat().unwrap().position(), position);
        assert!(!effects.contains(&Effect::VoiceStopped(Voice::MusicMute)));
        let (beat, _) = play.collectibles.leave();
        let (play, effects) = Play::new(&room(&[]), play.save, beat);
        assert!(play.collectibles.beat().is_none());
        assert_eq!(effects, [Effect::VoiceStopped(Voice::MusicMute)]);
    }

    #[test]
    fn fake_heart_lines_wait_for_dismissal_and_orbs_follow_their_target() {
        let mut room = room(&[HEART]);
        room.entities[0]
            .attributes
            .0
            .push(("fake".into(), Value::Bool(true)));
        let (mut play, _) = Play::new(&room, save(AreaMode::Normal), None);
        play.player.set_position((100, 160));
        play.world.add_solid(Rect::new(0, 160, 320, 8));
        play.collectibles.heart.as_mut().unwrap().step = HeartStep::Start;
        for key in ["CH9_FAKE_HEART", "CH9_KEEP_GOING"] {
            let mut heard = false;
            for _ in 0..2000 {
                let effects = play.tick();
                if effects.contains(&Effect::Say(key)) {
                    heard = true;
                    break;
                }
            }
            assert!(heard, "{key}");
            play.menu.text_open = true;
            for _ in 0..90 {
                assert!(play.tick().is_empty());
            }
            assert!(!play.save.session().flag(FAKE_HEART_FLAG));
            play.menu.text_open = false;
        }
        play.tick_until(|play| play.save.session().flag(FAKE_HEART_FLAG));
        assert!(!play.save.session().heart_gem);
        let from = Point { x: 160.0, y: 90.0 };
        play.collectibles
            .burst_heart(from, Some(Point { x: 160.0, y: -64.0 }));
        assert_eq!(play.collectibles.heart_orbs.len(), 10);
        let mut went_up = false;
        for _ in 0..120 {
            play.collectibles.advance_orbs(vec2(0.0, 180.0));
            went_up |= play
                .collectibles
                .heart_orbs
                .iter()
                .any(|orb| orb.position().y < -60.0);
        }
        assert!(went_up && play.collectibles.heart_orbs.is_empty());
    }
}
