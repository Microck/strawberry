//! The Epilogue's story: the door of the cabin, the party inside, the pie
//! that every berry went into, and the last tally.
//!
//! [`Epilogue`] is the story of one room. Make a new one with [`Epilogue::load`]
//! whenever a room loads, and call [`Epilogue::update`] each tick, after the
//! player has moved. While the game is paused, call [`Epilogue::update_paused`]
//! instead: the original's ending goes on behind the pause menu, though its
//! cast and its textbox do not.
//!
//! The level keeps the player, camera, sound and save, and does what each
//! [`Action`] says. It also asks, every tick:
//!
//! - [`Epilogue::skipping`]: while true, nothing else in the level moves.
//! - [`Epilogue::in_cutscene`]: the pause menu offers a skip, not a retry.
//! - [`Epilogue::can_pause`] and [`Epilogue::can_save_and_quit`].
//!
//! The player keeps moving during the scenes. The story starts [`State::Dummy`]
//! and gives walk commands after movement. The next player turn handles gravity,
//! collisions and any jump still in progress.
//!
//! The cabin door is a trigger of the map. Pass its event to
//! [`Epilogue::begin`]. Behind it waits [`Action::EnterCabin`], after which the
//! same story goes on: call [`Epilogue::enter_cabin`], not `load`, because the
//! screen is still fading.
//!
//! [`Flutterbirds`] are apart from the story, as other chapters have them too.
//!
//! The story ends with [`Action::LeaveChapter`]. The credits are the menu's.
//!
//! As in the Prologue, `async` functions that [`resume`] steps once a tick
//! stand in for the original's coroutines, so that each takes as many frames.

use std::cell::{RefCell, RefMut};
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
use crate::maps::{Point, Room};
use crate::player::{Facing, Player, State};
use crate::prologue::{Portraits, Zoom};
use crate::runtime::{Routine, DELTA, calc};
use crate::save::SaveData;
use crate::solids::{Rect, World};
use crate::triggers::Event;

/// The room behind the cabin door.
pub const CABIN_ROOM: &str = "inside";
/// What the tally counts berries against.
pub const BERRIES_OUT_OF: i32 = 175;

const WALK_SPEED: f32 = 64.0;
/// Middle of the 1920x1080 screen that text is laid out on.
const CENTER: Point = Point { x: 960.0, y: 540.0 };

// ---------------------------------------------------------------------------
// What goes in and out
// ---------------------------------------------------------------------------

/// Dialog keys: the party, the first look at the pie, and what it tastes like
/// by [`verdict`].
const LINES: [&str; 7] = [
    "EP_CABIN",
    "EP_PIE_START",
    "EP_PIE_DISAPPOINTED",
    "EP_PIE_GROSSED_OUT",
    "EP_PIE_OKAY",
    "EP_PIE_REALLY_GOOD",
    "EP_PIE_AMAZING",
];
const CABIN: usize = 0;
const PIE_START: usize = 1;
const FIRST_VERDICT: usize = 2;

/// Pictures of the portraits' atlas, by [`verdict`].
const PIES: [&str; 5] = ["final1", "final2", "final3", "final4", "final5"];

/// How good a pie so many berries make, from 0 to 4.
fn verdict(berries: i32) -> usize {
    match berries {
        ..20 => 0,
        20..50 => 1,
        50..90 => 2,
        90..150 => 3,
        _ => 4,
    }
}

/// The chapter's words in the player's language, laid out once.
pub struct Texts(Vec<Text>);

impl Texts {
    /// `metrics` and `line_height` are those of the language's font.
    pub fn new(
        language: &Language,
        metrics: &dyn Metrics,
        line_height: i32,
        save: Option<SaveField<'_>>,
    ) -> dialog::Result<Texts> {
        let (lines_per_page, max_line_width) = Textbox::page_size(line_height);
        let parse = |key: &&str| {
            let layout = Layout {
                language,
                metrics,
                max_line_width,
                lines_per_page: Some(lines_per_page),
                start_fade: 0.0,
                color: Color::LIGHT_GRAY,
                save,
                // Only `{%}` text draws from this, and the chapter has none.
                random: &mut |_| 0,
            };
            Text::parse(language.get(key), layout)
        };
        LINES.iter().map(parse).collect::<Result<_, _>>().map(Texts)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Input {
    /// Confirm or cancel went down this tick. Either turns the textbox's pages,
    /// but only confirm puts away the tally.
    pub confirm: bool,
    pub cancel: bool,
}

/// Something for the level to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Sounds, as for entities.
    Effect(Effect),
    StartDummy,
    WalkPlayer {
        facing: Facing,
        speed: f32,
    },
    EndWalk {
        facing: Facing,
        snap: Option<i32>,
    },
    StopPlayer,
    FacePlayer(Facing),
    PlacePlayer(i32),
    SetDashes(i32),
    /// How many dashes the session's inventory has from now on.
    SetMaxDashes(i32),
    /// Start the sound of the circle that opens on the cabin.
    StartOpeningSound(&'static str),
    /// Cut that sound.
    StopOpeningSound,
    /// Cut every sound in `bus:/gameplay_sfx`.
    StopGameplaySounds,
    /// A ring that distorts the view, growing over `seconds`.
    Burst {
        at: Point,
        seconds: f32,
        radius: (f32, f32),
        strength: f32,
    },
    /// Load [`CABIN_ROOM`] with a new player at the spawn point nearest its top
    /// left corner, facing right and free, and call [`Epilogue::enter_cabin`].
    /// Play no opening wipe: the story has its own.
    EnterCabin,
    /// Call `SaveData::complete_area`.
    CompleteArea,
    /// The screen is black. Save, and go to the map. There is no end screen.
    LeaveChapter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cutscene {
    Door,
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

/// Calls `step` once a tick with a time that goes from 0 up to, but not to, 1.
async fn ease(seconds: f32, mut step: impl FnMut(f32)) {
    let mut progress = 0.0;
    while progress < 1.0 {
        step(progress);
        frame().await;
        progress += DELTA / seconds;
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

/// Swings from 1 to nothing over `seconds`, so many times a second.
fn wiggle(time: f32, seconds: f32, frequency: f32) -> f32 {
    (TAU * frequency * time).cos() * (1.0 - time / seconds).max(0.0)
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

// ---------------------------------------------------------------------------
// Sprites
// ---------------------------------------------------------------------------

/// One animation from `Sprites.xml`.
struct Clip {
    /// Atlas images, without the frame number.
    path: &'static str,
    delay: f32,
    first: usize,
    count: usize,
    /// Starts over at its end. Otherwise the last image stays.
    loops: bool,
}

const fn clip(path: &'static str, delay: f32, first: usize, count: usize, loops: bool) -> Clip {
    Clip {
        path,
        delay,
        first,
        count,
        loops,
    }
}

static GRANNY_IDLE: Clip = clip("characters/oldlady/idle", 0.15, 0, 12, true);
static THEO_IDLE: Clip = clip("characters/theo/theo", 0.1, 0, 10, true);
static BIRD_SLEEP: Clip = clip("characters/bird/crow", 0.15, 45, 4, false);
static FLUTTERBIRD_IDLE: Clip = clip("scenery/flutterbird/idle", 0.1, 0, 1, true);
static FLUTTERBIRD_FLY: Clip = clip("scenery/flutterbird/flap", 0.1, 0, 2, true);
static BADELINE_HOVER: Clip = clip("characters/badeline/jumpSlow", 0.1, 2, 2, false);
static BADELINE_LAUGH: Clip = clip("characters/badeline/laugh", 0.04, 0, 6, true);
static OSHIRO_IDLE: Clip = clip("characters/oshiro/oshiro", 0.08, 31, 11, true);
static OSHIRO_SIDE: Clip = clip("characters/oshiro/oshiro", 0.1, 87, 7, true);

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

    fn update(&mut self) {
        self.timer += DELTA;
        if self.timer < self.clip.delay {
            return;
        }
        self.timer -= self.clip.delay;
        if self.frame + 1 < self.clip.count {
            self.frame += 1;
        } else if self.clip.loops {
            self.frame = 0;
        }
    }

    fn image(&self) -> (&'static str, usize) {
        (self.clip.path, self.clip.first + self.frame)
    }
}

// ---------------------------------------------------------------------------
// What the story sees after the player moves
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Body {
    x: f32,
    y: f32,
    facing: Facing,
    dead: bool,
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

/// Granny, Theo and the sleeping bird, who have one animation each.
#[derive(Clone)]
pub struct Guest {
    pub position: Point,
    /// Whether to mirror the image: the guest then faces left.
    pub mirrored: bool,
    animation: Animation,
}

impl Guest {
    fn new(position: Point, clip: &'static Clip, mirrored: bool) -> Guest {
        Guest {
            position,
            mirrored,
            animation: Animation::new(clip),
        }
    }

    /// Atlas image and frame. The bottom centre of Granny's and Theo's goes on
    /// `position`, and so does the bird's pixel (16, 24).
    pub fn image(&self) -> (&'static str, usize) {
        self.animation.image()
    }
}

/// Badeline, floating.
#[derive(Clone)]
pub struct Badeline {
    /// The middle of her feet, before `offset`.
    pub position: Point,
    /// How far she drifts from `position`. Round their sum down to whole pixels.
    pub offset: Point,
    pub facing: Facing,
    animation: Animation,
    /// How far she drifts at most, and which way.
    floatness: f32,
    float_direction: Point,
    float_angle: f32,
    /// Came this tick, so she first shows and moves on the next.
    fresh: bool,
}

impl Badeline {
    fn new(position: Point) -> Badeline {
        Badeline {
            position,
            offset: Point::default(),
            facing: Facing::Right,
            animation: Animation::new(&BADELINE_HOVER),
            floatness: 2.0,
            float_direction: point(0.0, 1.0),
            float_angle: 0.0,
            fresh: true,
        }
    }

    /// Her atlas image and frame. The image's bottom centre goes on her feet.
    /// The frame also places her hair, as `Sprites.xml` says for `badeline`.
    pub fn image(&self) -> (&'static str, usize) {
        self.animation.image()
    }

    fn update(&mut self, speaker: Option<&Portrait>) {
        self.animation.update();
        // Her portrait has stronger moods that would show here too, but the
        // chapter's words use none of them, in any language.
        let scoffs = shows(speaker, "badeline", |mood| {
            mood.eq_ignore_ascii_case("scoff")
        });
        self.animation.play(if scoffs {
            &BADELINE_LAUGH
        } else {
            &BADELINE_HOVER
        });
        // The original wraps the angle every tick, in doubles, and what that
        // rounds off adds up.
        let wrap = f64::from(4.0 * TAU);
        let angle = f64::from(self.float_angle + TAU * 0.25 * DELTA);
        self.float_angle = ((angle + wrap) % wrap) as f32;
        let drift = self.float_angle.sin() * self.floatness;
        let Point { x, y } = self.float_direction;
        self.offset = point(x * drift, y * drift);
    }
}

/// Whether this portrait shows `sprite` in such a mood.
fn shows(speaker: Option<&Portrait>, sprite: &str, mood: impl Fn(&str) -> bool) -> bool {
    speaker.is_some_and(|it| {
        let is = |name: &String| name.eq_ignore_ascii_case(sprite);
        it.sprite.as_ref().is_some_and(is) && it.animation.as_deref().is_some_and(mood)
    })
}

#[derive(Clone)]
pub struct Oshiro {
    pub position: Point,
    /// He squashes for a moment when he turns. A negative width mirrors him.
    pub scale: Point,
    animation: Animation,
    squash: Option<f32>,
    /// Came this tick, so he first shows and moves on the next.
    fresh: bool,
}

impl Oshiro {
    const SQUASH_SECONDS: f32 = 0.3;

    fn new(position: Point) -> Oshiro {
        Oshiro {
            position,
            scale: point(1.0, 1.0),
            animation: Animation::new(&OSHIRO_IDLE),
            squash: None,
            fresh: true,
        }
    }

    /// His atlas image and frame. The point 0.5 across and 0.667 down the image
    /// goes on `position`.
    pub fn image(&self) -> (&'static str, usize) {
        self.animation.image()
    }

    /// He stands sideways while his portrait does. Returns the sound of a turn.
    fn update(&mut self, textbox: Option<&Textbox>) -> Option<&'static str> {
        self.animation.update();
        let mut turn = None;
        if let Some(textbox) = textbox {
            let sideways = shows(textbox.portrait(), "oshiro", |mood| {
                let start = mood.get(..4);
                start.is_some_and(|start| start.eq_ignore_ascii_case("side"))
            });
            if sideways != self.animation.plays(&OSHIRO_SIDE) {
                self.animation
                    .play(if sideways { &OSHIRO_SIDE } else { &OSHIRO_IDLE });
                self.scale.x = -self.scale.x;
                self.squash = Some(0.0);
                turn = Some(if self.scale.x < 0.0 {
                    "event:/char/oshiro/chat_turn_left"
                } else {
                    "event:/char/oshiro/chat_turn_right"
                });
            }
        }
        if let Some(time) = &mut self.squash {
            *time += DELTA;
            let amount = 0.2 * wiggle(*time, Self::SQUASH_SECONDS, 2.0);
            self.scale = point(self.scale.x.signum() * (1.0 + amount), 1.0 - amount);
            self.squash = (*time < Self::SQUASH_SECONDS).then_some(*time);
        }
        turn
    }
}

/// The picture of the pie, on the 1920x1080 screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pie {
    /// Image of the portraits' atlas, which five kinds of ending pick from.
    pub image: &'static str,
    /// Where the image's middle goes.
    pub position: Point,
    pub alpha: f32,
    pub scale: f32,
    pub rotation: f32,
    pub backdrop: Backdrop,
}

/// What fills the screen behind the [`Pie`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backdrop {
    /// Nothing: the player skipped before the picture came up.
    None,
    Black,
    /// `finalbg` of the portraits' atlas, from the top left corner.
    Lit,
}

impl Pie {
    fn new(image: &'static str) -> Pie {
        Pie {
            image,
            position: CENTER,
            alpha: 1.0,
            scale: 1.0,
            rotation: 0.0,
            backdrop: Backdrop::None,
        }
    }
}

/// The file's totals, over the picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Tally {
    /// What the counters hang from.
    pub position: Point,
    pub berries: i32,
    pub deaths: i32,
    /// `h:mm:ss.fff`
    pub time: String,
    /// The deaths' icon bounces as it comes up.
    pub icon_scale: f32,
    age: f32,
}

impl Tally {
    /// Where to centre the berries, shown as so many of [`BERRIES_OUT_OF`].
    pub fn berries_at(&self) -> Point {
        point(self.position.x - 170.0, self.position.y)
    }

    /// Where to centre the deaths, with the icon of an A-Side.
    pub fn deaths_at(&self) -> Point {
        point(self.position.x + 170.0, self.position.y)
    }

    /// Where to centre the time from left to right. The height is what the
    /// original gives its `DrawTime`.
    pub fn time_at(&self) -> Point {
        point(self.position.x, self.position.y + 100.0)
    }
}

/// As the original writes it here: with the hours even if there are none.
fn file_time(ticks: i64) -> String {
    let millis = ticks / 10_000;
    let (hours, minutes) = (millis / 3_600_000, millis / 60_000 % 60);
    let (seconds, millis) = (millis / 1000 % 60, millis % 1000);
    format!("{hours}:{minutes:02}:{seconds:02}.{millis:03}")
}

/// Black but for a circle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spotlight {
    /// Centre on the 320x180 screen.
    pub focus: Point,
    /// Radius on the 1920x1080 screen.
    pub radius: f32,
}

/// Black over the screen, coming or going. Several can run at once, but only the
/// newest shows: a level draws the one wipe that it knows of.
#[derive(Clone, Copy)]
struct Wipe {
    id: u32,
    percent: f32,
    seconds: f32,
    /// To black, not from it.
    closing: bool,
    /// Open from this point. Without it, fade.
    focus: Option<Point>,
    /// Came this tick. It already shows, but first moves on the next.
    fresh: bool,
    /// A wipe completes one tick after reaching its target and leaves on the next.
    done: bool,
    gone: bool,
    /// The chapter ends with it.
    last: bool,
}

impl Wipe {
    fn opacity(&self) -> f32 {
        match (self.focus, self.closing) {
            (Some(_), _) => 0.0,
            (None, true) => cube_out(self.percent),
            (None, false) => 1.0 - cube_in(self.percent),
        }
    }

    /// It opens fast, holds a small circle, and opens fast again.
    fn spotlight(&self) -> Option<Spotlight> {
        const HELD: f32 = 288.0;
        let radius = if self.percent < 0.2 {
            cube_in_out(self.percent / 0.2) * HELD
        } else if self.percent < 0.8 {
            HELD
        } else {
            lerp(HELD, 1920.0, (self.percent - 0.8) / 0.2)
        };
        self.focus.map(|focus| Spotlight { focus, radius })
    }

    fn update(&mut self) {
        if self.fresh {
            return;
        }
        if self.done {
            self.gone = true;
        } else if self.percent < 1.0 {
            self.percent = approach(self.percent, 1.0, DELTA / self.seconds);
        } else {
            self.done = true;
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

// ---------------------------------------------------------------------------
// The stage
// ---------------------------------------------------------------------------

/// What a `{trigger}` in a text stands for.
#[derive(Clone, Copy)]
enum Cue {
    BadelineEmerges,
    OshiroEnters,
    OshiroSettles,
    MadelineTurns,
}

/// Everything the scripts share.
#[derive(Clone)]
struct Stage {
    texts: Rc<Texts>,
    /// What the file has counted so far.
    berries: i32,
    deaths: i32,
    time: i64,
    input: Input,

    body: Option<Body>,
    room_left: f32,

    granny: Option<Guest>,
    theo: Option<Guest>,
    bird: Option<Guest>,
    badeline: Option<Badeline>,
    oshiro: Option<Oshiro>,
    pie: Option<Pie>,
    tally: Option<Tally>,
    /// Black behind the picture and in front of the cabin.
    curtain: bool,
    shows_version: bool,
    version_alpha: f32,

    cutscene: Option<Cutscene>,
    /// The scene whose script starts with the next tick.
    coming: Option<Cutscene>,
    pause_locked: bool,
    textbox: Option<Textbox>,
    cues: &'static [Cue],
    /// The textbox came this tick, so it first shows and moves on the next.
    fresh_textbox: bool,
    zoom: Zoom,
    /// Back to front. As in the original, only the newest one keeps the game
    /// from pausing, and only it goes on behind the pause menu.
    wipes: Vec<Wipe>,
    wipes_made: u32,

    actions: Vec<Action>,
    /// Scripts that start on the next tick.
    fresh: Vec<Script>,
}

impl Stage {
    /// The wipe on screen. Older ones only run out behind it, and nothing
    /// takes its place once it is gone.
    fn shown_wipe(&self) -> Option<&Wipe> {
        self.wipes
            .last()
            .filter(|wipe| wipe.id == self.wipes_made && !wipe.gone)
    }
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
        self.get().fresh.push(Box::pin(script));
    }

    fn act(&self, action: Action) {
        self.get().actions.push(action);
    }

    // The cast

    fn body(&self) -> Body {
        self.get().body.expect("scripts run after the first look")
    }

    fn granny<T>(&self, change: impl FnOnce(&mut Guest) -> T) -> T {
        change(self.get().granny.as_mut().expect("the cabin has Granny"))
    }

    fn badeline<T>(&self, change: impl FnOnce(&mut Badeline) -> T) -> T {
        let mut stage = self.get();
        change(stage.badeline.as_mut().expect("Badeline has emerged"))
    }

    fn oshiro<T>(&self, change: impl FnOnce(&mut Oshiro) -> T) -> T {
        let mut stage = self.get();
        change(stage.oshiro.as_mut().expect("Oshiro has entered"))
    }

    fn pie(&self, change: impl FnOnce(&mut Pie)) {
        change(self.get().pie.as_mut().expect("the pie is on the table"));
    }

    /// DummyWalkToExact runs after the player's move. It snaps only after
    /// crossing the target. A wall stops the walk where the player stands.
    async fn walk_to(&self, x: i32, speed: f32) {
        let side = sign(x as f32 - self.body().x);
        if side == 0 {
            return;
        }
        let facing = facing(side);
        let snap = loop {
            let body = self.body();
            if body.dead || body.x == x as f32 || body.wall(side) {
                break None;
            }
            if sign(x as f32 - body.x) != side {
                break Some(x);
            }
            self.act(Action::WalkPlayer { facing, speed });
            frame().await;
        };
        self.act(Action::EndWalk { facing, snap });
    }

    // The view

    fn wipe(&self, seconds: f32, closing: bool, focus: Option<Point>) -> u32 {
        let mut stage = self.get();
        stage.wipes_made += 1;
        let id = stage.wipes_made;
        stage.wipes.push(Wipe {
            id,
            percent: 0.0,
            seconds,
            closing,
            focus,
            fresh: true,
            done: false,
            gone: false,
            last: false,
        });
        id
    }

    async fn wiped(&self, id: u32) {
        let runs = |stage: &Stage| stage.wipes.iter().any(|it| it.id == id && it.percent < 1.0);
        while runs(&self.get()) {
            frame().await;
        }
    }

    /// Fades to black.
    async fn close(&self, seconds: f32) {
        let wipe = self.wipe(seconds, true, None);
        nested(self.wiped(wipe)).await;
    }

    // Words

    /// Shows a text, and runs `cues` at its triggers.
    async fn say(&self, line: usize, cues: &'static [Cue]) {
        {
            let mut stage = self.get();
            stage.textbox = Some(Textbox::new(stage.texts.0[line].clone()));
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
// The door
// ---------------------------------------------------------------------------

/// The player walks up to the door, `x`, while the screen fades.
async fn enter_door(stage: Shared, x: f32) {
    stage.get().cutscene = Some(Cutscene::Door);
    stage.act(Action::StartDummy);
    let walker = stage.clone();
    stage.spawn(async move { walker.walk_to(x as i32, WALK_SPEED * 0.7).await });
    let viewer = stage.clone();
    stage.spawn(async move {
        // The room is as wide as the view, so the camera stays at its left.
        let left = viewer.get().room_left;
        viewer.get().zoom.focus = point(x - left, 90.0);
        ease(2.0, |progress| {
            viewer.get().zoom.factor = lerp(1.0, 2.0, sine_in_out(progress));
        })
        .await;
        viewer.get().zoom.factor = 2.0;
    });
    stage.close(2.0).await;
    stage.get().cutscene = None;
    open_door(&stage);
}

fn open_door(stage: &Shared) {
    stage.act(Action::StartOpeningSound(
        "event:/game/general/spotlight_intro",
    ));
    stage.act(Action::EnterCabin);
}

// ---------------------------------------------------------------------------
// The party
// ---------------------------------------------------------------------------

async fn ending(stage: Shared) {
    stage.get().zoom = Zoom {
        factor: 2.0,
        focus: point(164.0, 120.0),
    };
    // The circle that opens on the room gives way to a fade.
    stage.act(Action::StopOpeningSound);
    stage.get().wipes.retain(|wipe| wipe.focus.is_none());
    stage.wipe(0.5, false, None);
    frame().await;
    stage.act(Action::StartDummy);
    wait(1.0).await;
    let x = stage.body().x as i32 + 16;
    nested(stage.walk_to(x, WALK_SPEED)).await;
    wait(0.25).await;
    const CUES: &[Cue] = &[
        Cue::BadelineEmerges,
        Cue::OshiroEnters,
        Cue::OshiroSettles,
        Cue::MadelineTurns,
    ];
    nested(stage.say(CABIN, CUES)).await;
    stage.close(1.5).await;
    stage.get().curtain = true;
    nested(stage.say(PIE_START, &[])).await;
    wait(0.5).await;
    let verdict = serve_pie(&stage).await;
    nested(stage.say(FIRST_VERDICT + verdict, &[])).await;
    wait(0.25).await;

    let from = stage.get().pie.expect("it was served");
    ease(2.0, |progress| {
        let eased = cube_out(progress);
        stage.pie(|pie| {
            pie.position = lerp_point(from.position, CENTER, eased);
            pie.scale = lerp(from.scale, 1.0, eased);
            pie.rotation = lerp(from.rotation, 0.0, eased);
        });
    })
    .await;
    stage.get().cutscene = None;
    end_party(&stage);
}

/// Shows the picture, and moves it down to make room for the last words.
async fn serve_pie(stage: &Shared) -> usize {
    let verdict = verdict(stage.get().berries);
    stage.get().pie = Some(Pie {
        backdrop: Backdrop::Black,
        ..Pie::new(PIES[verdict])
    });
    ease(1.0, |progress| {
        stage.pie(|pie| {
            pie.alpha = cube_in(progress);
            pie.scale = 1.0 + 0.25 * (1.0 - progress);
            pie.rotation = 0.05 * (1.0 - progress);
        });
    })
    .await;
    // It keeps the last step's tilt, as in the original.
    stage.pie(|pie| {
        pie.alpha = 1.0;
        pie.backdrop = Backdrop::Lit;
    });
    wait(2.0).await;
    let low = point(CENTER.x, CENTER.y + 140.0);
    ease(1.0, |progress| {
        let eased = cube_out(progress);
        stage.pie(|pie| {
            pie.position = lerp_point(CENTER, low, eased);
            pie.scale = 0.65 + 0.35 * (1.0 - eased);
            pie.rotation = -0.025 * eased;
        });
    })
    .await;
    verdict
}

/// Leaves the picture alone on the screen, whether the player saw it all or
/// skipped to here, and brings in the tally.
fn end_party(stage: &Shared) {
    {
        let mut stage = stage.get();
        let mut pie = Pie::new(PIES[verdict(stage.berries)]);
        // Skipping leaves what is behind the picture as it was.
        if let Some(before) = stage.pie {
            pie.backdrop = before.backdrop;
        }
        stage.pie = Some(pie);
        stage.textbox = None;
        stage.actions.push(Action::StopPlayer);
    }
    stage.spawn(show_tally(stage.clone()));
}

async fn show_tally(stage: Shared) {
    {
        let mut stage = stage.get();
        stage.cutscene = Some(Cutscene::Ending);
        stage.pause_locked = true;
    }
    wait(0.5).await;
    let (from, to) = (point(960.0, 1180.0), point(960.0, 940.0));
    {
        let mut stage = stage.get();
        stage.tally = Some(Tally {
            position: from,
            berries: stage.berries,
            deaths: stage.deaths,
            time: file_time(stage.time),
            icon_scale: 1.2,
            age: 0.0,
        });
    }
    ease(0.5, |progress| {
        if let Some(tally) = &mut stage.get().tally {
            tally.position = lerp_point(from, to, cube_out(progress));
        }
    })
    .await;
    stage.get().shows_version = true;
    wait(0.25).await;
    while !stage.get().input.confirm {
        frame().await;
    }
    stage.get().shows_version = false;
    wait(0.25).await;
    stage.act(Action::CompleteArea);
    stage.wipe(0.5, true, None);
    if let Some(wipe) = stage.get().wipes.last_mut() {
        wipe.last = true;
    }
}

// ---------------------------------------------------------------------------
// What happens while they talk
// ---------------------------------------------------------------------------

async fn run_cue(stage: Shared, cue: Cue) {
    match cue {
        Cue::BadelineEmerges => badeline_emerges(&stage).await,
        Cue::OshiroEnters => oshiro_enters(&stage).await,
        Cue::OshiroSettles => {
            let from = stage.oshiro(|oshiro| oshiro.position);
            let to = point(from.x + 40.0, from.y + 8.0);
            ease(1.0, |progress| {
                stage.oshiro(|oshiro| oshiro.position = lerp_point(from, to, progress));
            })
            .await;
            stage.granny(|granny| granny.mirrored = false);
            frame().await;
        }
        Cue::MadelineTurns => {
            wait(0.1).await;
            stage.act(Action::FacePlayer(facing(-stage.body().facing.sign())));
            wait(0.1).await;
        }
    }
}

/// She leaves the player's body, and takes the second dash with her.
async fn badeline_emerges(stage: &Shared) {
    let body = stage.body();
    let from = point(body.x, body.y);
    let to = point(from.x - 12.0, from.y - 16.0);
    {
        let mut stage = stage.get();
        stage.badeline = Some(Badeline::new(from));
        stage.actions.extend([
            Action::Burst {
                at: point(body.x, body.y - 5.5),
                seconds: 0.5,
                radius: (8.0, 32.0),
                strength: 0.5,
            },
            Action::SetMaxDashes(1),
            Action::SetDashes(1),
            sound("event:/char/badeline/maddy_split", from),
        ]);
    }
    frame().await;
    // She sways across the way she goes.
    let across = point(0.8, -0.6);
    let mut speed = 0.0;
    while stage.badeline(|her| her.position != to) {
        speed = approach(speed, 120.0, 240.0 * DELTA);
        stage.badeline(|her| {
            her.position = approach_point(her.position, to, speed * DELTA);
            her.floatness = approach(her.floatness, 4.0, 8.0 * DELTA);
            her.float_direction = approach_point(her.float_direction, across, 12.0 * DELTA);
        });
        frame().await;
    }
    while stage.badeline(|her| her.floatness != 2.0) {
        stage.badeline(|her| her.floatness = approach(her.floatness, 2.0, 8.0 * DELTA));
        frame().await;
    }
    frame().await;
}

/// Everyone changes places in the dark, and he rises through the floor.
async fn oshiro_enters(stage: &Shared) {
    stage.close(1.5).await;
    stage.get().curtain = true;
    wait(0.25).await;
    let player_was = stage.body().x;
    let player_x = stage.granny(|granny| granny.position.x) + 8.0;
    stage.act(Action::PlacePlayer(player_x as i32));
    stage.act(Action::FacePlayer(Facing::Left));
    stage.badeline(|her| {
        her.position.x = player_x + 12.0;
        her.facing = Facing::Left;
    });
    let granny = stage.granny(|granny| {
        granny.position.x = player_was + 8.0;
        granny.position
    });
    {
        let mut stage = stage.get();
        if let Some(theo) = &mut stage.theo {
            theo.position.x += 16.0;
        }
        stage.oshiro = Some(Oshiro::new(point(granny.x - 24.0, granny.y + 4.0)));
        stage.curtain = false;
    }
    stage.wipe(1.0, false, None);
    wait(0.25).await;
    while stage.oshiro(|oshiro| oshiro.position.y > granny.y - 4.0) {
        stage.oshiro(|oshiro| oshiro.position.y -= 32.0 * DELTA);
        frame().await;
    }
}

// ---------------------------------------------------------------------------
// Skipping, and the textbox
// ---------------------------------------------------------------------------

/// Runs alone: nothing else moves until it ends.
async fn skip(stage: Shared, cutscene: Cutscene) {
    stage.close(0.25).await;
    match cutscene {
        Cutscene::Door => {
            open_door(&stage);
            stage.get().zoom = Zoom::default();
            let wipe = stage.wipe(0.25, false, None);
            // The original adds this one to the screen by hand, so it moves at
            // once.
            if let Some(wipe) = stage.get().wipes.last_mut() {
                wipe.fresh = false;
            }
            nested(stage.wiped(wipe)).await;
        }
        Cutscene::Ending => {
            end_party(&stage);
            stage.get().zoom = Zoom::default();
        }
    }
    // The party has begun behind a skipped door, but this counts as its end
    // too, so nobody can skip it.
    stage.get().cutscene = None;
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
        self.stage.act(sound(event, Point::default()));
    }
}

// ---------------------------------------------------------------------------
// Flutterbirds
// ---------------------------------------------------------------------------

/// Little birds that hop about and fly off together when someone comes near.
/// The level keeps them beside the story and updates them itself.
///
/// They stand before everyone. Those that have taken off go before the
/// foreground terrain too, though not before the foreground decals.
#[derive(Clone, Default)]
pub struct Flutterbirds {
    /// In the order in which they move and are drawn, back to front.
    birds: Vec<Flutterbird>,
    effects: Vec<FlutterEffect>,
}

#[derive(Clone)]
pub struct Flutterbird {
    /// Its place among the room's birds. [`FlutterEffect`] names birds by it.
    pub id: usize,
    /// Bottom centre of the image.
    pub position: Point,
    /// Mirrored when `x` is negative.
    pub scale: Point,
    pub color: Color,
    animation: Animation,
    start: Point,
    mood: Mood,
    gone: bool,
}

/// What the level hears and sees of the birds.
#[derive(Clone, Debug, PartialEq)]
pub enum FlutterEffect {
    /// Start a sound that follows the bird. [`TWEET`] loops until stopped.
    SoundStarted { bird: usize, event: &'static str },
    /// Let that sound fade out.
    SoundStopped { bird: usize, event: &'static str },
    /// A sound that stays where it was made.
    Sound { event: &'static str, at: Point },
    /// One particle of `ParticleTypes.Dust`, sent straight up in front.
    Dust(Point),
}

/// The sound of a bird that nothing has scared yet.
pub const TWEET: &str = "event:/game/general/birdbaby_tweet_loop";
const FLY_AWAY: &str = "event:/game/general/birdbaby_flyaway";

/// What a bird is about. `side` is where it flees to: -1, 0 or 1.
#[derive(Clone, Copy)]
enum Mood {
    Settled,
    Looking {
        delay: f32,
        passed: f32,
    },
    Hopping {
        from: Point,
        to: Point,
        progress: f32,
    },
    Startled {
        side: i32,
        delay: f32,
    },
    Hesitating {
        side: i32,
        left: f32,
    },
    TakingOff {
        side: i32,
        from: Point,
        progress: f32,
    },
    Flying {
        side: i32,
        velocity: Point,
    },
}

/// What the birds know of the level this tick.
#[derive(Clone, Copy, Debug)]
pub struct Surroundings {
    /// The player's feet.
    pub player: (i32, i32),
    /// Seconds that the level has run, this tick included.
    pub clock: f32,
    pub camera_top: f32,
    pub room_top: f32,
}

impl Flutterbirds {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        tour.all("flutterbird", self.birds.iter_mut().map(|bird| &mut bird.position));
    }

    /// Finds the room's birds. `random` gives numbers from 0 up to 1. To colour
    /// them as the original does, it must be the generator that the room's
    /// other entities were made with.
    pub fn load(room: &Room, random: &mut dyn FnMut() -> f64) -> Flutterbirds {
        const COLORS: [Color; 4] = [
            Color::rgb(0x89, 0xfb, 0xff),
            Color::rgb(0xf0, 0xfc, 0x6c),
            Color::rgb(0xf4, 0x93, 0xff),
            Color::rgb(0x93, 0xba, 0xff),
        ];
        let mut flock = Flutterbirds::default();
        let entities = room.entities.iter().filter(|it| it.name == "flutterbird");
        for (id, entity) in entities.enumerate() {
            let position = point(
                room.bounds.x as f32 + entity.position.x,
                room.bounds.y as f32 + entity.position.y,
            );
            flock.birds.push(Flutterbird {
                id,
                position,
                scale: point(1.0, 1.0),
                color: COLORS[(random() * 4.0) as usize],
                animation: Animation::new(&FLUTTERBIRD_IDLE),
                start: position,
                mood: Mood::Settled,
                gone: false,
            });
            flock.effects.push(FlutterEffect::SoundStarted {
                bird: id,
                event: TWEET,
            });
        }
        flock
    }

    /// Back to front.
    pub fn birds(&self) -> &[Flutterbird] {
        &self.birds
    }

    /// What has happened since the last call. Call it after `load` too.
    pub fn take_effects(&mut self) -> Vec<FlutterEffect> {
        std::mem::take(&mut self.effects)
    }

    /// Runs one tick, after the player has moved. Not while the game is paused,
    /// a cutscene is being skipped or the room changes.
    pub fn update(&mut self, around: Surroundings, random: &mut dyn FnMut() -> f64) {
        self.birds.retain(|bird| !bird.gone);
        let mut risen = Vec::new();
        for index in 0..self.birds.len() {
            let bird = &mut self.birds[index];
            let flew = bird.flies();
            bird.update(around, random, &mut self.effects);
            if !bird.flies() || bird.gone {
                continue;
            }
            if !flew {
                risen.push(bird.id);
            }
            let (Mood::Flying { side, .. }, at) = (bird.mood, bird.position) else {
                continue;
            };
            if calc::scene_interval(around.clock, DELTA, 0.1) && at.y > around.camera_top + 32.0 {
                self.startle_near(at, side, random);
            }
        }
        // Those that have taken off now come after all the others.
        self.birds
            .sort_by_key(|bird| risen.iter().position(|id| *id == bird.id).map(|at| at + 1));
    }

    /// A bird that passes over others takes them along.
    fn startle_near(&mut self, at: Point, side: i32, random: &mut dyn FnMut() -> f64) {
        let mut near: Vec<&mut Flutterbird> = self
            .birds
            .iter_mut()
            .filter(|it| !it.scared())
            .filter(|it| (at.x - it.position.x).abs() < 48.0)
            .filter(|it| (at.y - it.position.y).abs() < 48.0)
            .collect();
        near.sort_by_key(|bird| bird.id);
        for bird in near {
            bird.startle(side, random() as f32 * 0.25, &mut self.effects);
        }
    }
}

impl Flutterbird {
    /// Atlas image and frame.
    pub fn image(&self) -> (&'static str, usize) {
        self.animation.image()
    }

    /// Whether it is drawn before the foreground terrain.
    pub fn flies(&self) -> bool {
        matches!(self.mood, Mood::Flying { .. })
    }

    fn scared(&self) -> bool {
        !matches!(
            self.mood,
            Mood::Settled | Mood::Looking { .. } | Mood::Hopping { .. }
        )
    }

    fn update(
        &mut self,
        around: Surroundings,
        random: &mut dyn FnMut() -> f64,
        effects: &mut Vec<FlutterEffect>,
    ) {
        self.scale.x = approach(self.scale.x, sign(self.scale.x) as f32, 4.0 * DELTA);
        self.scale.y = approach(self.scale.y, 1.0, 4.0 * DELTA);
        self.animation.update();
        match self.mood {
            Mood::Settled => self.look(around, random, effects),
            Mood::Looking { delay, passed } if passed + DELTA < delay => {
                let passed = passed + DELTA;
                self.mood = Mood::Looking { delay, passed };
                self.watch(around, random, effects);
            }
            Mood::Looking { .. } => {
                effects.push(FlutterEffect::Sound {
                    event: "event:/game/general/birdbaby_hop",
                    at: self.position,
                });
                let (from, start) = (self.position, self.start);
                let to = point(start.x + (-4.0 + random() as f32 * 8.0), start.y);
                self.scale.x = sign(to.x - from.x) as f32;
                let progress = 0.0;
                self.mood = Mood::Hopping { from, to, progress };
            }
            Mood::Hopping { from, to, progress } => {
                let progress = progress + DELTA * 4.0;
                if progress < 1.0 {
                    let top = point((from.x + to.x) / 2.0, (from.y + to.y) / 2.0 - 14.0);
                    self.position = curve(from, top, to, progress);
                    self.mood = Mood::Hopping { from, to, progress };
                } else {
                    self.scale = point(sign(self.scale.x) as f32 * 1.4, 0.6);
                    self.position = to;
                    self.look(around, random, effects);
                }
            }
            Mood::Startled { side, delay } => {
                self.mood = Mood::Hesitating { side, left: delay };
            }
            Mood::Hesitating { side, left } if left > 0.0 => {
                let left = left - DELTA;
                self.mood = Mood::Hesitating { side, left };
            }
            Mood::Hesitating { side, .. } => {
                self.animation.play(&FLUTTERBIRD_FLY);
                self.scale = point(-side as f32 * 1.25, 1.25);
                effects.push(FlutterEffect::Dust(self.position));
                let (from, progress) = (self.position, 0.0);
                self.mood = Mood::TakingOff {
                    side,
                    from,
                    progress,
                };
            }
            Mood::TakingOff {
                side,
                from,
                progress,
            } => {
                let progress = progress + DELTA * 3.0;
                if progress < 1.0 {
                    let to = point(from.x + side as f32 * 4.0, from.y - 8.0);
                    self.position = lerp_point(from, to, cube_out(progress));
                    self.mood = Mood::TakingOff {
                        side,
                        from,
                        progress,
                    };
                } else {
                    self.scale.x = -self.scale.x;
                    self.fly(side, point(side as f32 * 8.0, -32.0), around, effects);
                }
            }
            Mood::Flying { side, velocity } => self.fly(side, velocity, around, effects),
        }
    }

    /// Stays a while before the next hop.
    fn look(
        &mut self,
        around: Surroundings,
        random: &mut dyn FnMut() -> f64,
        effects: &mut Vec<FlutterEffect>,
    ) {
        let (delay, passed) = (0.25 + random() as f32, 0.0);
        self.mood = Mood::Looking { delay, passed };
        self.watch(around, random, effects);
    }

    fn watch(
        &mut self,
        around: Surroundings,
        random: &mut dyn FnMut() -> f64,
        effects: &mut Vec<FlutterEffect>,
    ) {
        let (x, y) = (around.player.0 as f32, around.player.1 as f32);
        let Point { x: left, y: top } = self.position;
        if (x - left).abs() < 48.0 && y > top - 40.0 && y < top + 8.0 {
            self.startle(sign(left - x), random() as f32 * 0.2, effects);
        }
    }

    fn startle(&mut self, side: i32, delay: f32, effects: &mut Vec<FlutterEffect>) {
        let bird = self.id;
        effects.push(FlutterEffect::SoundStopped { bird, event: TWEET });
        let event = FLY_AWAY;
        effects.push(FlutterEffect::SoundStarted { bird, event });
        self.mood = Mood::Startled { side, delay };
    }

    /// Speeds up until it is over the top of the room.
    fn fly(
        &mut self,
        side: i32,
        mut velocity: Point,
        around: Surroundings,
        effects: &mut Vec<FlutterEffect>,
    ) {
        if self.position.y + 8.0 > around.room_top {
            velocity.x += side as f32 * 64.0 * DELTA;
            velocity.y -= 128.0 * DELTA;
            self.position.x += velocity.x * DELTA;
            self.position.y += velocity.y * DELTA;
        } else {
            let (bird, event) = (self.id, FLY_AWAY);
            effects.push(FlutterEffect::SoundStopped { bird, event });
            self.gone = true;
        }
        self.mood = Mood::Flying { side, velocity };
    }
}

/// The point at `t` of a curve that `top` bends.
fn curve(from: Point, top: Point, to: Point, t: f32) -> Point {
    let back = 1.0 - t;
    let at = |a: f32, b: f32, c: f32| back * back * a + 2.0 * back * t * b + t * t * c;
    point(at(from.x, top.x, to.x), at(from.y, top.y, to.y))
}

// ---------------------------------------------------------------------------
// The story of a room
// ---------------------------------------------------------------------------

#[derive(PartialEq, Eq)]
#[derive(Clone)]
enum Party {
    Absent,
    Queued,
    Active,
}

pub struct Epilogue {
    stage: Shared,
    party: Party,
    scripts: Vec<Script>,
    /// The `{trigger}` that the textbox waits for.
    cue: Option<Script>,
    skip: Option<Script>,
}

impl Epilogue {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        let stage = &mut *self.stage.get();
        tour.all("guest granny", stage.granny.iter_mut().map(|it| &mut it.position));
        tour.all("guest theo", stage.theo.iter_mut().map(|it| &mut it.position));
        tour.all("guest bird", stage.bird.iter_mut().map(|it| &mut it.position));
        tour.all("guest badeline", stage.badeline.iter_mut().map(|it| &mut it.position));
        tour.all("guest oshiro", stage.oshiro.iter_mut().map(|it| &mut it.position));
    }

    /// A copy with a stage of its own. Scripts do not come along: see
    /// [`crate::runtime::copy_whole`].
    pub(crate) fn copy(&self) -> Epilogue {
        Epilogue {
            stage: self.stage.copy(),
            party: self.party.clone(),
            scripts: self.scripts.clone(),
            cue: self.cue.clone(),
            skip: self.skip.clone(),
        }
    }

    /// Sets up a room, with its guests and story.
    pub fn load(room: &Room, save: &SaveData, texts: Rc<Texts>) -> Epilogue {
        let shared = Shared(Rc::new(RefCell::new(Stage {
            texts,
            berries: save.total_strawberries,
            deaths: save.total_deaths,
            time: save.time,
            input: Input::default(),
            body: None,
            room_left: 0.0,
            granny: None,
            theo: None,
            bird: None,
            badeline: None,
            oshiro: None,
            pie: None,
            tally: None,
            curtain: false,
            shows_version: false,
            version_alpha: 0.0,
            cutscene: None,
            coming: None,
            pause_locked: false,
            textbox: None,
            cues: &[],
            fresh_textbox: false,
            zoom: Zoom::default(),
            wipes: Vec::new(),
            wipes_made: 0,
            actions: Vec::new(),
            fresh: Vec::new(),
        })));
        shared.get().furnish(room);
        Epilogue {
            stage: shared,
            party: Party::Absent,
            scripts: Vec::new(),
            cue: None,
            skip: None,
        }
    }

    /// Starts the scene at the cabin door on the next tick. `left` is the left
    /// edge of its trigger. Call it after this tick's [`Epilogue::update`].
    /// Returns false for events that are not this chapter's.
    pub fn begin(&mut self, event: Event, left: f32) -> bool {
        if event != Event::EpilogueDoor {
            return false;
        }
        self.stage.get().coming = Some(Cutscene::Door);
        self.stage.spawn(enter_door(self.stage.clone(), left));
        true
    }

    /// Goes on in [`CABIN_ROOM`], as [`Action::EnterCabin`] asks.
    pub fn enter_cabin(&mut self, room: &Room) {
        self.scripts.clear();
        {
            let stage = &mut *self.stage.get();
            stage.fresh.clear();
            stage.body = None;
            stage.zoom = Zoom::default();
            stage.furnish(room);
        }
        self.party = Party::Queued;
        // From the player, who stands at the room's only spawn point.
        let bounds = room.bounds;
        let spawn = room.spawns.first().copied().unwrap_or_default();
        let focus = point(spawn.x - bounds.x as f32, spawn.y - bounds.y as f32);
        self.stage.wipe(1.8, false, Some(focus));
        self.stage.spawn(ending(self.stage.clone()));
    }

    /// Runs one tick. `portraits` hears from the textbox only while one is on
    /// screen.
    pub fn update(
        &mut self,
        input: Input,
        player: &Player,
        world: &World,
        portraits: &mut dyn Portraits,
    ) -> Vec<Action> {
        self.take_input(input);
        if let Some(skip) = &mut self.skip {
            if resume(skip) {
                self.skip = None;
            }
        } else {
            self.stage.get().observe_player(player, world);
            self.stage.get().coming = None;
            self.run_scripts();
            // A textbox moves before those who came while it was open, but after
            // everyone when it is one of the later ones, over the curtain.
            let curtain = self.stage.get().curtain;
            if curtain {
                self.stage.get().update_cast();
            }
            self.update_textbox(portraits);
            if !curtain {
                self.stage.get().update_cast();
            }
        }
        self.finish(false)
    }

    /// Runs one tick behind the pause menu.
    pub fn update_paused(&mut self, input: Input) -> Vec<Action> {
        self.take_input(input);
        if self.party == Party::Active {
            self.run_scripts();
        }
        // Behind the menu, whoever comes is there at once.
        self.stage.get().settle();
        self.finish(true)
    }

    fn take_input(&mut self, input: Input) {
        let mut stage = self.stage.get();
        // The door adds CS08_Ending at end of frame. Added runs next tick,
        // even while a skipped door's wipe still suspends the scripts.
        if self.party == Party::Queued {
            self.party = Party::Active;
            stage.cutscene = Some(Cutscene::Ending);
        }
        stage.input = input;
        // Whatever came in the last tick is there from now on.
        stage.wipes.retain_mut(|wipe| {
            wipe.fresh = false;
            !wipe.gone
        });
        stage.settle();
    }

    fn run_scripts(&mut self) {
        {
            let stage = &mut *self.stage.get();
            let version = f32::from(u8::from(stage.shows_version));
            stage.version_alpha = approach(stage.version_alpha, version, 5.0 * DELTA);
            if let Some(tally) = &mut stage.tally {
                tally.age += DELTA;
                tally.icon_scale = 1.0 + 0.2 * wiggle(tally.age, 0.5, 3.0);
            }
            self.scripts.append(&mut stage.fresh);
        }
        self.scripts.retain_mut(|script| !resume(script));
    }

    fn update_textbox(&mut self, portraits: &mut dyn Portraits) {
        // The cues change the stage, so the box leaves it meanwhile.
        let (mut textbox, cues) = {
            let mut stage = self.stage.get();
            if stage.fresh_textbox {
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

    /// What closes each tick, even while a cutscene is being skipped.
    fn finish(&self, paused: bool) -> Vec<Action> {
        let stage = &mut *self.stage.get();
        let newest = stage.wipes_made;
        for wipe in &mut stage.wipes {
            if !paused || wipe.id == newest {
                wipe.update();
            }
        }
        let left = stage.wipes.iter().any(|wipe| wipe.gone && wipe.last);
        if left {
            stage.actions.push(Action::LeaveChapter);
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
        self.scripts.clear();
        self.cue = None;
        {
            let mut stage = self.stage.get();
            stage.fresh.clear();
            stage.textbox = None;
            if cutscene == Cutscene::Ending {
                stage.actions.push(Action::StopGameplaySounds);
            }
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

    /// Whether the story lets the player pause now. It does not while the
    /// screen fades, nor from the tally on.
    pub fn can_pause(&self) -> bool {
        let stage = self.stage.get();
        stage.shown_wipe().is_none() && !stage.pause_locked && self.skip.is_none()
    }

    /// Whether the pause menu offers to save and quit. Not inside the cabin.
    pub fn can_save_and_quit(&self) -> bool {
        self.party != Party::Active
    }

    // For drawing. Each borrows the stage, so let go before the next update.

    pub fn zoom(&self) -> Zoom {
        self.stage.get().zoom
    }

    /// Whether a wipe of its own is on, which takes the place of the level's.
    pub fn is_wiping(&self) -> bool {
        self.stage.get().shown_wipe().is_some()
    }

    /// Opacity of the black over everything.
    pub fn darkness(&self) -> f32 {
        self.stage.get().shown_wipe().map_or(0.0, Wipe::opacity)
    }

    /// All but this circle is black.
    pub fn spotlight(&self) -> Option<Spotlight> {
        self.stage.get().shown_wipe().and_then(Wipe::spotlight)
    }

    /// Opacity of the game's version number over the tally. The original shows
    /// it only to those who have the speedrun clock on.
    pub fn version_alpha(&self) -> f32 {
        self.stage.get().version_alpha
    }

    pub fn draw_with<T>(&self, draw: impl FnOnce(Cast<'_>) -> T) -> T {
        let stage = self.stage.get();
        draw(Cast {
            bird: stage.bird.as_ref(),
            oshiro: stage.oshiro.as_ref().filter(|him| !him.fresh),
            theo: stage.theo.as_ref(),
            badeline: stage.badeline.as_ref().filter(|her| !her.fresh),
            granny: stage.granny.as_ref(),
            curtain: stage.curtain,
            pie: stage.pie.as_ref(),
            tally: stage.tally.as_ref(),
            textbox: stage.textbox.as_ref().filter(|_| !stage.fresh_textbox),
        })
    }
}

/// What [`Epilogue::draw_with`] shows. The first five are in the world, among
/// which only Granny goes in front of the player. The rest is on the screen, in
/// this order.
#[derive(Clone, Copy)]
pub struct Cast<'a> {
    pub bird: Option<&'a Guest>,
    pub oshiro: Option<&'a Oshiro>,
    pub theo: Option<&'a Guest>,
    pub badeline: Option<&'a Badeline>,
    pub granny: Option<&'a Guest>,
    /// The world is hidden in black.
    pub curtain: bool,
    pub pie: Option<&'a Pie>,
    pub tally: Option<&'a Tally>,
    pub textbox: Option<&'a Textbox>,
}

impl Stage {
    /// Reads what stands in the room.
    fn furnish(&mut self, room: &Room) {
        let (left, top) = (room.bounds.x as f32, room.bounds.y as f32);
        self.room_left = left;
        for entity in &room.entities {
            let at = point(left + entity.position.x, top + entity.position.y);
            let is =
                |kind: &str, value: &str| entity.attributes.text(kind).as_deref() == Some(value);
            match entity.name.as_str() {
                "npc" if is("npc", "granny_08_inside") => {
                    self.granny = Some(Guest::new(at, &GRANNY_IDLE, true));
                }
                "npc" if is("npc", "theo_08_inside") => {
                    self.theo = Some(Guest::new(at, &THEO_IDLE, true));
                }
                "bird" if is("mode", "Sleeping") => {
                    self.bird = Some(Guest::new(at, &BIRD_SLEEP, true));
                }
                _ => {}
            }
        }
    }

    fn observe_player(&mut self, player: &Player, world: &World) {
        let it = player.hitbox();
        let hitbox = Rect::new(it.x, it.y, it.width, it.height);
        let (x, y) = player.position();
        self.body = Some(Body {
            x: x as f32,
            y: y as f32,
            facing: player.facing,
            dead: player.state() == State::Dead,
            wall_left: world.solid_at(hitbox.offset(-1, 0)).is_some(),
            wall_right: world.solid_at(hitbox.offset(1, 0)).is_some(),
        });
    }

    /// Those who came lately are there from now on.
    fn settle(&mut self) {
        self.fresh_textbox = false;
        if let Some(badeline) = &mut self.badeline {
            badeline.fresh = false;
        }
        if let Some(oshiro) = &mut self.oshiro {
            oshiro.fresh = false;
        }
    }

    fn update_cast(&mut self) {
        let guests = [&mut self.granny, &mut self.theo, &mut self.bird];
        for guest in guests.into_iter().flatten() {
            guest.animation.update();
        }
        // It is made facing left, and turns as it first moves.
        if let Some(bird) = &mut self.bird {
            bird.mirrored = false;
        }
        let textbox = self.textbox.as_ref();
        if let Some(badeline) = self.badeline.as_mut().filter(|her| !her.fresh) {
            badeline.update(textbox.and_then(Textbox::portrait));
        }
        if let Some(oshiro) = self.oshiro.as_mut().filter(|him| !him.fresh)
            && let Some(turn) = oshiro.update(textbox)
        {
            self.actions.push(sound(turn, oshiro.position));
        }
    }
}
