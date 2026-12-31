//! The seekers of Mirror Temple that hunt the player, the statues that some
//! hatch from, and the dread they spread: slow time and a warped screen. The
//! seeker that the player steers in the void is [`crate::temple`]'s.
//!
//! [`Seekers`] is all of this for one room. Make a new one with
//! [`Seekers::load`] when a room loads, after `Platforms` and `Temple`, whose
//! solids it looks up. On a room change or reload, clear the old room's
//! effects with [`Dread::after_death`]. Then, each tick that no freeze takes:
//!
//! 1. [`Seekers::before_player`], with the player and the camera as the last
//!    tick left them, but this tick's time;
//! 2. `Holdables::before_player`, with [`Seekers::touchables`] among its
//!    `touchables`. For `SeekerHit` call [`Seekers::struck`];
//! 3. [`Seekers::spread_dread`], with the same scene as step 1;
//! 4. the player's update, then [`Seekers::touch`] while they are alive;
//! 5. `Holdables::after_player`, as in step 2;
//! 6. [`Seekers::after_player`], with the player and the camera as they are now.
//!
//! Do what [`Seekers::take_effects`] returns after steps 1, 4 and 6. None of
//! this runs while the player moves to another room.
//!
//! When a solid moves, call [`Seekers::platform_moved`], just as
//! `Holdables::platform_moved`. Seekers never ride one.
//!
//! [`Seekers::time_rate`] is how fast everything runs from the next tick on.
//! [`Scene::delta`] must already be shortened by it.
//!
//! Barriers and cracked blocks belong to `Temple`. Barriers are solid to
//! seekers alone, so this makes them so for the length of each seeker's move. A
//! block that breaks lets things through at once, and
//! [`Effect::BlockBroken`] tells `Temple` to do the rest.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use crate::motion::Tour;
use crate::geometry::solid_between;
use crate::holdables::{Machinery, SolidKind, Touchable};
use crate::maps::Room;
use crate::player::{self, Player, Vec2, vec2};
use crate::solids::{
    AIR, Actor, Axis, Grip, Hit, PlatformId, PlatformKind, Rect, Surface, TILE_SIZE, World,
};
use crate::runtime::{Random, calc};

/// The map entities that [`Seekers::load`] turns into something. It also looks
/// up the `seekerBarrier`s and `templeCrackedBlock`s that `Temple` owns.
pub const HANDLED: [&str; 2] = ["seeker", "seekerStatue"];

/// Higher depths update first and are drawn further back.
pub const DEPTH: i32 = -200;
pub const STATUE_DEPTH: i32 = 8999;
pub const SHOCKWAVE_DEPTH: i32 = -199;

const VIEW: (f32, f32) = (320.0, 180.0);

const SIGHT_SQUARED: f32 = 160.0 * 160.0;
/// Beyond this it hurries.
const FAR_SQUARED: f32 = 112.0 * 112.0;
const BLAST_RADIUS: f32 = 40.0;

const IDLE_ACCEL: f32 = 200.0;
const IDLE_SPEED: f32 = 50.0;
const CHASE_ACCEL: f32 = 600.0;
const PATROL_SPEED: f32 = 25.0;
const PATROL_WAIT: f32 = 0.4;
/// It goes to one of this many patrol points nearest the player.
const PATROL_CHOICES: usize = 3;
/// In tiles, before it is cut down to its corners.
const LONGEST_PATH: usize = 999;
const SPOTTED_SPEED: f32 = 60.0;
const LOSE_PLAYER_TIME: f32 = 0.6;
const WIND_UP_SPEED: f32 = -60.0;
const ATTACK_START_SPEED: f32 = 180.0;
const ATTACK_SPEED: f32 = 260.0;
const ATTACK_ACCEL: f32 = 300.0;
/// Radians per second, 35 degrees.
const ATTACK_TURN: f32 = 0.610_865_24;
const STUN_ACCEL: f32 = 150.0;
const SKID_ACCEL: f32 = 200.0;
const STRONG_SKID_ACCEL: f32 = 400.0;
/// At this speed a wall stuns it.
const SLAM_SPEED: f32 = 100.0;

// The game's Mono runtime works out a whole expression in `f64` and rounds only
// what it stores or passes on. A single operation rounds the same either way,
// so only longer expressions below are written out in `f64`.

fn approach(value: f32, target: f32, step: f32) -> f32 {
    calc::approach(value, target, step)
}

/// `Math.Sign`: zero has no sign, unlike [`f32::signum`].
fn sign(value: f32) -> i32 {
    i32::from(value > 0.0) - i32::from(value < 0.0)
}

/// The vector made this long, or zero if it has no direction.
fn with_length(vector: Vec2, length: f32) -> Vec2 {
    calc::safe_normalize_len(vector, length)
}

fn normalized(vector: Vec2) -> Vec2 {
    calc::safe_normalize(vector)
}

fn approach_point(from: Vec2, target: Vec2, step: f32) -> Vec2 {
    calc::approach_vector(from, target, step)
}

fn length_squared(vector: Vec2) -> f32 {
    calc::length_squared(vector)
}

fn distance_squared(a: Vec2, b: Vec2) -> f32 {
    length_squared(a - b)
}

fn dot(a: Vec2, b: Vec2) -> f32 {
    calc::dot(a, b)
}

fn angle(vector: Vec2) -> f32 {
    calc::angle(vector)
}

fn from_angle(angle: f32, length: f32) -> Vec2 {
    calc::angle_to_vector(angle, length)
}

fn turn_towards(from: f32, to: f32, most: f32) -> f32 {
    calc::angle_approach(from, to, most)
}

/// `Calc.Map`.
fn map(value: f32, from: (f32, f32), to: (f32, f32)) -> f32 {
    calc::map(value, from.0, from.1, to.0, to.1)
}

/// `Calc.ClampedMap`, which passes the part on to be clamped, and so rounds it.
fn clamped_map(value: f32, from: (f32, f32), to: (f32, f32)) -> f32 {
    calc::clamped_map(value, from.0, from.1, to.0, to.1)
}

fn point(at: (i32, i32)) -> Vec2 {
    vec2(at.0 as f32, at.1 as f32)
}

// ---------------------------------------------------------------------------
// What goes in and out
// ---------------------------------------------------------------------------

/// What seekers need to know about the player.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Prey {
    /// Where their feet are.
    pub position: Vec2,
    pub center: Vec2,
    /// Collides with platforms.
    pub hitbox: Rect,
    /// They died during this very tick. After that, pass no prey at all.
    pub dead: bool,
}

impl Prey {
    pub fn of(player: &Player) -> Prey {
        Prey {
            position: point(player.position()),
            center: player.center(),
            hitbox: from_player(player.hitbox()),
            dead: player.death().is_some(),
        }
    }
}

fn from_player(rect: player::Rect) -> Rect {
    Rect::new(rect.x, rect.y, rect.width, rect.height)
}

/// What the rest of the room is up to right now.
#[derive(Clone, Copy, Debug)]
pub struct Scene<'a> {
    /// `None` while they are gone.
    pub prey: Option<Prey>,
    /// The top left of the view, with its fraction.
    pub camera: Vec2,
    /// Seconds since the chapter began, this tick included.
    pub time: f32,
    /// Seconds that this tick lasts, once slowed down.
    pub delta: f32,
    /// Where Theo's crystal is, from `Holdables::theo`.
    pub theo: Option<Vec2>,
    /// The middles of the touch switches, in the order the map lists them.
    pub switches: &'a [Vec2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParticleKind {
    /// `Seeker.P_Attack`
    Attack,
    /// `Seeker.P_HitWall`
    HitWall,
    /// `Seeker.P_Stomp`
    Stomp,
    /// `Seeker.P_Regen`
    Regenerate,
    /// `Seeker.P_BreakOut`
    BreakOut,
}

/// Something for the rest of the game to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Effect {
    /// Call `Player::explode_launch`, snapping up but not only to the sides.
    LaunchPlayer { from: Vec2 },
    /// Call `Holdables::explode_theo`.
    LaunchTheo { from: Vec2 },
    /// Turn on the touch switch at `index` of [`Scene::switches`], if it is
    /// not on yet. This repeats for as long as a seeker is there.
    SwitchTouched { index: usize },
    /// A seeker bounced off this barrier. It and those next to it must flash.
    BarrierHit(PlatformId),
    /// This cracked block broke. Things already pass through. It must leave its
    /// debris, make its sound, and stay away if it is persistent.
    BlockBroken { platform: PlatformId, from: Vec2 },
    /// A sound that stays where it was.
    Sound {
        event: &'static str,
        position: Vec2,
    },
    /// A sound that follows the seeker.
    Voice { by: u32, event: &'static str },
    /// It leaves the room for good, crushed: `DeathEffect` in hot pink.
    Crushed { position: Vec2 },
    /// Leave an after-image of this seeker, `99e550`, for half a second.
    Trail { by: u32 },
    Particles {
        kind: ParticleKind,
        count: u32,
        position: Vec2,
        /// How far from `position` they may appear.
        range: Vec2,
        /// Radians. `None` leaves it to the kind.
        angle: Option<f32>,
    },
    /// `Displacement.AddBurst`.
    Burst {
        position: Vec2,
        seconds: f32,
        radius: (f32, f32),
        strength: f32,
    },
    /// Shake the screen this way: `DirectionalShake`.
    Shake { direction: Vec2 },
    /// Medium strength, for a medium time.
    Rumble,
    /// Pause the game for this many seconds.
    Freeze(f32),
}

/// What the seekers do to time and to the screen. It outlives the room.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dread {
    /// `Engine.TimeRate`.
    pub time_rate: f32,
    /// `Distort.GameRate`.
    pub game_rate: f32,
    /// `Distort.Anxiety`, and where on the screen it comes from, from 0 to 1.
    pub anxiety: f32,
    pub origin: Vec2,
    noise: f32,
    enabled: bool,
}

impl Default for Dread {
    /// For the start of a chapter, and for loading one.
    fn default() -> Dread {
        Dread {
            time_rate: 1.0,
            game_rate: 1.0,
            anxiety: 0.0,
            origin: vec2(0.5, 0.5),
            noise: 0.0,
            enabled: true,
        }
    }
}

impl Dread {
    /// Both a respawn and a room exit clear the effects of an attack.
    pub fn after_death(self) -> Dread {
        Dread {
            time_rate: 1.0,
            game_rate: 1.0,
            anxiety: 0.0,
            ..self
        }
    }

    fn update(&mut self, seekers: &[Seeker], scene: &Scene, random: &mut Random) {
        if !self.enabled {
            self.enabled = !seekers.is_empty();
            return;
        }
        let delta = scene.delta;
        if calc::scene_interval(scene.time, delta, 0.05) {
            self.noise = fraction(random) * 0.4 - 0.2;
        }
        let (mut time_rate, mut anxiety) = (1.0, 0.0);
        if let Some(prey) = scene.prey.filter(|prey| !prey.dead) {
            let nearest = |counts: fn(&Seeker) -> bool| {
                let near = seekers.iter().filter(|seeker| counts(seeker));
                near.map(|seeker| distance_squared(prey.center, seeker.position()))
                    .reduce(f32::min)
            };
            if let Some(far) = nearest(Seeker::is_attacking) {
                time_rate = clamped_map(far, (256.0, 4096.0), (0.5, 1.0));
            }
            if let Some(far) = nearest(|seeker| !seeker.is_regenerating()) {
                anxiety = clamped_map(far, (256.0, 16384.0), (1.0, 0.0));
            }
            let part = |at: f32, camera: f32, size: f32| {
                ((f64::from(at) - f64::from(camera)) / f64::from(size)) as f32
            };
            self.origin = vec2(
                part(prey.center.x, scene.camera.x, VIEW.0),
                part(prey.center.y, scene.camera.y, VIEW.1),
            );
        }
        self.time_rate = approach(self.time_rate, time_rate, 4.0 * delta);
        let game_rate = map(self.time_rate, (0.5, 1.0), (0.0, 1.0));
        self.game_rate = approach(self.game_rate, game_rate, delta * 2.0);
        self.anxiety = approach(self.anxiety, (0.5 + self.noise) * anxiety, 8.0 * delta);
        self.enabled = !(self.time_rate == 1.0
            && self.game_rate == 1.0
            && self.anxiety == 0.0
            && seekers.is_empty());
    }
}

/// From 0 to 1.
fn fraction(random: &mut Random) -> f32 {
    (f64::from(random.next()) / f64::from(i32::MAX)) as f32
}

// ---------------------------------------------------------------------------
// Finding a way
// ---------------------------------------------------------------------------

/// A way through the open tiles of the room, from one point to another, as the
/// corners to go by. `None` if there is none, or if either end is in a wall or
/// outside the room.
///
/// The original keeps the open tiles in a list that it searches by halves, but
/// changes their costs in place, so the list is not always sorted. Going up or
/// down makes the cost half as much again, so in a tall room it grows past what
/// an `i32` holds and turns negative. Which way comes out depends on both, so
/// this must do the very same.
fn find_path(world: &World, room: Rect, from: Vec2, to: Vec2) -> Option<Vec<Vec2>> {
    #[derive(Clone, Copy)]
    struct Tile {
        solid: bool,
        cost: i32,
        parent: Option<(i32, i32)>,
    }
    const STEPS: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];

    let (left, top) = (room.x / TILE_SIZE, room.y / TILE_SIZE);
    let (width, height) = (room.width / TILE_SIZE, room.height / TILE_SIZE);
    let index = |(x, y): (i32, i32)| {
        ((0..width).contains(&x) && (0..height).contains(&y)).then(|| (y * width + x) as usize)
    };
    let mut tiles: Vec<Tile> = (0..width * height)
        .map(|index| Tile {
            solid: world.terrain().tile(left + index % width, top + index / width) != AIR,
            cost: i32::MAX,
            parent: None,
        })
        .collect();
    for solid in solids(world) {
        let rect = solid.rect;
        let columns = rect.x.div_euclid(TILE_SIZE)..=(rect.right() - 1).div_euclid(TILE_SIZE);
        for y in rect.y.div_euclid(TILE_SIZE)..=(rect.bottom() - 1).div_euclid(TILE_SIZE) {
            for x in columns.clone() {
                if let Some(index) = index((x - left, y - top)) {
                    tiles[index].solid = true;
                }
            }
        }
    }

    let tile_of = |at: Vec2| {
        let tile = |at: f32| (at / TILE_SIZE as f32).floor() as i32;
        (tile(at.x) - left, tile(at.y) - top)
    };
    let (start, end) = (tile_of(from), tile_of(to));
    let (first, last) = (index(start)?, index(end)?);
    if tiles[first].solid || tiles[last].solid {
        return None;
    }
    tiles[first].cost = 0;
    let mut open = vec![start];
    // From a tile to itself there is no way: nothing gets cheaper than the start.
    let mut is_found = false;
    'search: while let Some(here) = open.pop() {
        let Tile { cost, parent, .. } = tiles[index(here)?];
        for step in STEPS {
            let next = (here.0 + step.0, here.1 + step.1);
            let Some(at) = index(next).filter(|at| !tiles[*at].solid) else {
                continue;
            };
            // Keep off the walls, go straight on, and rather sideways.
            let by_wall = STEPS.iter().any(|side| {
                index((next.0 + side.0, next.1 + side.1)).is_some_and(|at| tiles[at].solid)
            });
            let mut price = if by_wall { 7 } else { 1 };
            if parent.is_some_and(|parent| next.0 != parent.0 && next.1 != parent.1) {
                price += 4;
            }
            if step.1 != 0 {
                price += (cost as f32 * 0.5) as i32;
            }
            let price = cost.wrapping_add(price);
            if tiles[at].cost <= price {
                continue;
            }
            tiles[at].cost = price;
            tiles[at].parent = Some(here);
            // `List.BinarySearch`, the dearest first.
            let (mut low, mut high) = (0, open.len());
            while low < high {
                let middle = low + (high - low - 1) / 2;
                let other = tiles[index(open[middle])?].cost;
                match price.wrapping_sub(other).cmp(&0) {
                    std::cmp::Ordering::Equal => {
                        low = middle;
                        break;
                    }
                    std::cmp::Ordering::Less => low = middle + 1,
                    std::cmp::Ordering::Greater => high = middle,
                }
            }
            open.insert(low, next);
            if next == end {
                is_found = true;
                break 'search;
            }
        }
    }
    if !is_found {
        return None;
    }

    let mut path = Vec::new();
    let mut tile = end;
    while tile != start {
        // Costs that turned negative can lead round in circles. The original
        // gives up here too.
        if path.len() == LONGEST_PATH {
            return None;
        }
        let middle = |tile: i32, room: i32| (tile * TILE_SIZE + TILE_SIZE / 2 + room) as f32;
        path.push(vec2(middle(tile.0, room.x), middle(tile.1, room.y)));
        tile = tiles[index(tile)?].parent?;
    }
    // Only the corners matter.
    let mut index = 1;
    while index + 1 < path.len() {
        let (a, b, c) = (path[index - 1], path[index], path[index + 1]);
        if (a.x == b.x && b.x == c.x) || (a.y == b.y && b.y == c.y) {
            path.remove(index);
        } else {
            index += 1;
        }
    }
    path.reverse();
    Some(path)
}

// ---------------------------------------------------------------------------
// What is in the way
// ---------------------------------------------------------------------------

fn solids(world: &World) -> impl Iterator<Item = &crate::solids::Platform> {
    let platforms = world.platforms().iter();
    platforms.filter(|it| it.kind == PlatformKind::Solid && it.collidable)
}

/// Whether a seeker's body would touch a solid at a point that may lie between
/// pixels.
fn is_blocked(world: &World, at: Vec2) -> bool {
    let (left, top) = (at.x - 3.0, at.y - 3.0);
    // The original cuts off the fraction, but only for the terrain.
    let cells = Rect::new(left as i32, top as i32, 6, 6);
    world.terrain().overlaps(cells)
        || solids(world).any(|solid| {
            let rect = solid.rect;
            left < rect.right() as f32
                && left + 6.0 > rect.x as f32
                && top < rect.bottom() as f32
                && top + 6.0 > rect.y as f32
        })
}

fn circle_overlaps(center: Vec2, radius: f32, left: f32, top: f32, size: (f32, f32)) -> bool {
    let nearest = vec2(
        center.x.clamp(left, left + size.0),
        center.y.clamp(top, top + size.1),
    );
    distance_squared(center, nearest) < radius * radius
}

fn circle_overlaps_rect(center: Vec2, radius: f32, rect: Rect) -> bool {
    let size = (rect.width as f32, rect.height as f32);
    circle_overlaps(center, radius, rect.x as f32, rect.y as f32, size)
}

fn is_in_view(camera: Vec2, at: Vec2, margin: f32) -> bool {
    let (left, top) = (camera.x.floor() - margin, camera.y.floor() - margin);
    let (right, bottom) = (left + VIEW.0 + margin * 2.0, top + VIEW.1 + margin * 2.0);
    at.x >= left && at.x < right && at.y >= top && at.y < bottom
}

// ---------------------------------------------------------------------------
// Pictures
// ---------------------------------------------------------------------------

/// Frames of one of the `characters/monsters` images. Many lead back to
/// themselves, so only the address tells two apart.
struct Clip {
    path: &'static str,
    delay: f32,
    first: usize,
    count: usize,
    /// What comes after it. Without any, its last frame stays.
    next: Option<&'static Clip>,
    /// It turns the seeker around, which shows once it ends.
    flips: bool,
}

impl PartialEq for Clip {
    fn eq(&self, other: &Clip) -> bool {
        std::ptr::eq(self, other)
    }
}

impl std::fmt::Debug for Clip {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(formatter, "{} {}", self.path, self.first)
    }
}

const PREDATOR: &str = "characters/monsters/predator";

macro_rules! clips {
    ($($name:ident: $path:expr, $delay:literal, $first:literal, $count:literal, $next:expr, $flips:literal;)*) => {
        $(static $name: Clip = Clip {
            path: $path,
            delay: $delay,
            first: $first,
            count: $count,
            next: $next,
            flips: $flips,
        };)*
    };
}

// `Sprites.xml`.
clips! {
    IDLE: PREDATOR, 0.08, 0, 20, Some(&IDLE), false;
    SEARCH: PREDATOR, 0.08, 0, 40, Some(&SEARCH), false;
    SPOT: PREDATOR, 0.07, 40, 4, Some(&SPOTTED), false;
    SPOTTED: PREDATOR, 0.07, 44, 5, Some(&SPOTTED), false;
    WIND_UP: PREDATOR, 0.07, 103, 5, Some(&ATTACKING), false;
    ATTACKING: PREDATOR, 0.07, 49, 5, Some(&ATTACKING), false;
    TAKE_HIT: PREDATOR, 0.07, 108, 14, Some(&STUNNED), false;
    STUNNED: PREDATOR, 0.07, 122, 2, Some(&STUNNED), false;
    PULSE: PREDATOR, 0.04, 144, 8, Some(&PULSE), false;
    RECOVER: "characters/monsters/rebirth", 0.07, 0, 11, None, false;
    SKID: PREDATOR, 0.07, 129, 5, Some(&ATTACKING), true;
    FLIP_MOUTH: PREDATOR, 0.05, 61, 3, Some(&SPOTTED), true;
    FLIP_EYES: PREDATOR, 0.05, 68, 7, Some(&SEARCH), true;
    STATUE: PREDATOR, 0.07, 75, 1, Some(&STATUE), false;
    HATCH: PREDATOR, 0.05, 75, 28, Some(&IDLE), false;
    SHOCKWAVE: "characters/monsters/Shockwave", 0.05, 0, 19, None, false;
}

/// An image of the `Gameplay` atlas, by path and number. Draw its middle at the
/// thing's position.
pub type Image = (&'static str, usize);

/// A sprite whose frames nothing listens to.
#[derive(Clone, Copy, Debug)]
struct Picture {
    clip: &'static Clip,
    frame: usize,
    timer: f32,
}

impl Picture {
    fn new(clip: &'static Clip) -> Picture {
        Picture {
            clip,
            frame: 0,
            timer: 0.0,
        }
    }

    fn image(&self) -> Image {
        (self.clip.path, self.clip.first + self.frame)
    }

    /// Goes on by a tick. Returns whether that went past the last frame, and
    /// leaves the frame there for the caller to deal with.
    fn step(&mut self, delta: f32) -> bool {
        self.timer += delta;
        if self.timer < self.clip.delay {
            return false;
        }
        self.timer -= self.clip.delay;
        self.frame += 1;
        self.frame >= self.clip.count
    }
}

/// The ring that spreads from a seeker as it recovers.
#[derive(Clone, Copy, Debug)]
pub struct Shockwave {
    pub position: Vec2,
    picture: Picture,
}

impl Shockwave {
    pub fn image(&self) -> Image {
        self.picture.image()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hatch {
    /// When the player comes near.
    Distance,
    /// When the player is to its right.
    PlayerRightOfX,
}

/// The stone that a seeker breaks out of.
#[derive(Clone, Debug)]
pub struct Statue {
    pub position: Vec2,
    id: u32,
    hatch: Hatch,
    nodes: Vec<Vec2>,
    picture: Picture,
    /// Seconds until more of the stone flies off.
    crumbles_in: Option<f32>,
}

impl Statue {
    pub fn image(&self) -> Image {
        self.picture.image()
    }

    pub fn is_hatching(&self) -> bool {
        self.picture.clip == &HATCH
    }

    /// Shows the seeker that takes its place in the next tick.
    fn is_hatched(&self) -> bool {
        self.picture.clip == &IDLE
    }
}

/// Swings a value back and forth as it dies down.
#[derive(Clone, Copy, Debug, Default)]
struct Wiggle {
    value: f32,
    left: f32,
    angle: f32,
}

impl Wiggle {
    const DURATION: f32 = 0.8;
    const FREQUENCY: f32 = 2.0;

    fn start(&mut self) {
        *self = Wiggle {
            value: 1.0,
            left: 1.0,
            angle: 0.0,
        };
    }

    fn update(&mut self, delta: f32) {
        if self.left <= 0.0 {
            return;
        }
        let delta = f64::from(delta);
        let turn = f64::from(TAU * Self::FREQUENCY) * delta;
        self.angle = (f64::from(self.angle) + turn) as f32;
        let part = f64::from(1.0 / Self::DURATION) * delta;
        self.left = ((f64::from(self.left) - part) as f32).max(0.0);
        self.value = (f64::from(f64::from(self.angle).cos() as f32) * f64::from(self.left)) as f32;
    }
}

/// The slow drift of a seeker at rest, from -1 to 1.
#[derive(Clone, Copy, Debug)]
struct Sway {
    frequency: f32,
    angle: f32,
}

impl Sway {
    fn update(&mut self, delta: f32) {
        let turn = f64::from(TAU) * f64::from(self.frequency) * f64::from(delta);
        let angle = (f64::from(self.angle) + turn) as f32;
        // The original wraps the angle after four turns.
        let turns = f64::from(PI * 8.0);
        self.angle = ((f64::from(angle) + turns) % turns) as f32;
    }

    fn value(self) -> f32 {
        f64::from(self.angle).sin() as f32
    }
}

// ---------------------------------------------------------------------------
// A seeker
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Rests, or goes to where it last saw the player.
    Idle,
    /// Goes from one of its patrol points to another.
    Patrol,
    /// Sees the player, and gets into place for an attack.
    Spotted,
    /// Winds up, then dashes at the player.
    Attack,
    Stunned,
    /// Missed the player, and brakes.
    Skidding,
    /// The player jumped on it. Nothing touches it until it bursts back.
    Regenerating,
    Returned,
}

/// What a state does over time, as the original's coroutines do: a step, then a
/// wait of at least a tick.
#[derive(Clone, Copy, Debug)]
struct Routine {
    running: bool,
    wait: f32,
    step: u8,
}

/// How the player and a seeker met.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Contact {
    /// It kills them, and knocks them this way.
    Bite { direction: Vec2 },
    /// It is stunned, so they push each other off.
    Shove { from: Vec2 },
    /// They jumped on it.
    Stomp { top: f32 },
}

#[derive(Clone)]
pub struct Seeker {
    /// Names it for as long as the room lasts.
    pub id: u32,
    pub speed: Vec2,
    /// How strong its light is, from 0 to 1.
    pub light: f32,
    /// How far to draw it from its position.
    pub shake: Vec2,
    body: Actor,
    nodes: Vec<Vec2>,
    state: State,
    routine: Routine,
    /// Picks patrol points. The room's name seeds it, so they come in the same
    /// order each time.
    random: Random,

    /// Where it saw the player last, or its patrol point.
    target: Vec2,
    has_spotted: bool,
    sees_player: bool,
    /// The target that `path` was made for.
    path_target: Vec2,
    path: Option<Vec<Vec2>>,
    path_index: usize,

    patrol_wait: f32,
    lose_timer: f32,
    turn_delay: f32,
    attack_speed: f32,
    winds_up: bool,
    skids_hard: bool,
    sway: [Sway; 2],

    /// Which way it looks, and which way its image still does: -1 or 1.
    facing: i32,
    image_facing: i32,
    picture: Picture,
    /// The clip ended, and nothing came after it.
    is_still: bool,
    /// What to show once it has turned.
    after_turn: Option<&'static Clip>,
    stretch: Vec2,
    wiggle: Wiggle,
    shaking: bool,
    shake_timer: f32,
    /// Left edge and width of the box to jump on, from its position.
    lid: (i32, i32),
    crushed: bool,
}

/// What a seeker's tick passes around.
struct Stage<'a> {
    scene: Scene<'a>,
    world: &'a mut World,
    machinery: &'a mut dyn Machinery,
    room: Rect,
    barriers: &'a [PlatformId],
    blocks: &'a [PlatformId],
    shockwaves: &'a mut Vec<Shockwave>,
    random: &'a mut Random,
    effects: &'a mut Vec<Effect>,
}

impl Stage<'_> {
    fn sound(&mut self, event: &'static str, position: Vec2) {
        self.effects.push(Effect::Sound { event, position });
    }

    /// Breaks the cracked blocks that `is_hit` picks.
    fn break_blocks(&mut self, from: Vec2, is_hit: impl Fn(Rect) -> bool) {
        for id in self.blocks {
            if let Some(block) = self.world.platform_mut(*id)
                && block.collidable
                && is_hit(block.rect)
            {
                block.collidable = false;
                let platform = *id;
                self.effects.push(Effect::BlockBroken { platform, from });
            }
        }
    }

    fn set_barriers(&mut self, collidable: bool) {
        for id in self.barriers {
            if let Some(barrier) = self.world.platform_mut(*id) {
                barrier.collidable = collidable;
            }
        }
    }
}

/// A ring of particles that fly outwards.
fn ring(
    kind: ParticleKind,
    center: Vec2,
    reach: (i32, i32),
    random: &mut Random,
    effects: &mut Vec<Effect>,
) {
    for index in 0..36 {
        let angle = index as f32 * PI / 18.0;
        let off = (fraction(random) * 2.0 - 1.0) * PI / 90.0;
        let far = reach.0 as f32 + random.below((reach.1 - reach.0) as usize) as f32;
        effects.push(Effect::Particles {
            kind,
            count: 1,
            position: center + from_angle(angle + off, far),
            range: Vec2::ZERO,
            angle: Some(angle),
        });
    }
}

impl Seeker {
    fn new(id: u32, position: Vec2, nodes: Vec<Vec2>, seed: i32, prey: Option<Prey>) -> Seeker {
        let (x, y) = (position.x as i32, position.y as i32);
        let mut body = Actor::new(Rect::new(x - 3, y - 3, 6, 6));
        body.grip = Grip::Nothing;
        body.rides_one_ways = false;
        body.ignores_one_ways = true;
        let facing = match prey.map_or(0, |prey| sign(prey.position.x - position.x)) {
            0 => 1,
            side => side,
        };
        Seeker {
            id,
            speed: Vec2::ZERO,
            light: 1.0,
            shake: Vec2::ZERO,
            body,
            nodes,
            state: State::Idle,
            routine: Routine {
                running: true,
                wait: 0.0,
                step: 0,
            },
            random: Random::new(seed),
            target: Vec2::ZERO,
            has_spotted: false,
            sees_player: false,
            path_target: Vec2::ZERO,
            path: None,
            path_index: 0,
            patrol_wait: 0.0,
            lose_timer: 0.0,
            turn_delay: 0.0,
            attack_speed: 0.0,
            winds_up: false,
            skids_hard: false,
            sway: [0.5, 0.7].map(|frequency| Sway {
                frequency,
                angle: 0.0,
            }),
            facing,
            image_facing: facing,
            picture: Picture::new(&IDLE),
            is_still: false,
            after_turn: None,
            stretch: vec2(1.0, 1.0),
            wiggle: Wiggle::default(),
            shaking: false,
            shake_timer: 0.0,
            lid: (-8, 16),
            crushed: false,
        }
    }

    fn at(&self) -> (i32, i32) {
        (self.body.rect.x + 3, self.body.rect.y + 3)
    }

    /// The middle of its body, and of its image.
    pub fn position(&self) -> Vec2 {
        point(self.at())
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn image(&self) -> Image {
        self.picture.image()
    }

    /// Negative widths mirror the image.
    pub fn scale(&self) -> Vec2 {
        let scale = self.stretch * (1.0 - 0.3 * self.wiggle.value);
        vec2(scale.x * self.image_facing as f32, scale.y)
    }

    /// Where its white light begins to fade, and where it ends.
    pub fn light_radius(&self) -> (f32, f32) {
        if self.is_regenerating() {
            (16.0, 32.0)
        } else {
            (32.0, 64.0)
        }
    }

    /// Dashing at the player, not only winding up to it.
    pub fn is_attacking(&self) -> bool {
        self.state == State::Attack && !self.winds_up
    }

    /// While it is, nothing touches it.
    pub fn is_regenerating(&self) -> bool {
        self.state == State::Regenerating
    }

    /// The area it attacks with.
    pub fn attack_area(&self) -> Rect {
        let (x, y) = self.at();
        Rect::new(x - 6, y - 2, 12, 8)
    }

    /// The area to jump on.
    pub fn lid_area(&self) -> Rect {
        let (x, y) = self.at();
        Rect::new(x + self.lid.0, y - 8, self.lid.1, 6)
    }

    // Its image

    fn play(&mut self, clip: &'static Clip) {
        if self.is_still || self.picture.clip != clip {
            // An interrupted turn is over at once.
            self.after_turn = None;
            self.finish_turn();
            self.picture = Picture::new(clip);
            self.is_still = false;
        }
    }

    /// Shows the turn that its image owed, as the last frame of a turn does.
    fn finish_turn(&mut self) {
        if self.picture.clip.flips && self.image_facing != self.facing {
            self.image_facing = self.facing;
            if let Some(clip) = self.after_turn.take() {
                self.play(clip);
            }
        }
    }

    fn animate(&mut self, delta: f32) {
        if self.is_still || !self.picture.step(delta) {
            return;
        }
        let clip = self.picture.clip;
        self.finish_turn();
        if self.picture.clip != clip {
            return;
        }
        if let Some(next) = clip.next {
            self.after_turn = None;
            self.picture.clip = next;
            self.picture.frame = 0;
        } else {
            self.picture.frame = clip.count - 1;
            self.is_still = true;
        }
    }

    /// Turns to a side, if any, and then shows `clip`.
    fn turn(&mut self, side: f32, clip: Option<&'static Clip>) {
        if side != 0.0 {
            self.facing = sign(side);
        }
        if self.image_facing != self.facing {
            self.play(match self.state {
                State::Skidding => &SKID,
                State::Attack | State::Spotted => &FLIP_MOUTH,
                _ => &FLIP_EYES,
            });
            self.after_turn = clip;
        } else if let Some(clip) = clip {
            self.play(clip);
        }
    }

    fn update_shake(&mut self, scene: &Scene, random: &mut Random) {
        if self.shaking && self.shake_timer > 0.0 {
            self.shake_timer -= scene.delta;
            if self.shake_timer <= 0.0 {
                self.shaking = false;
                self.shake = Vec2::ZERO;
                return;
            }
        }
        if self.shaking && calc::scene_interval(scene.time, scene.delta, 0.05) {
            // `Random.ShakeVector`, which likes to be off.
            let mut offset = || [-1.0, -1.0, 0.0, 1.0, 1.0][random.below(5)];
            self.shake = vec2(offset(), offset());
        }
    }

    // Seeing and going

    /// A little above the target.
    fn goal(&self) -> Vec2 {
        vec2(self.target.x, self.target.y - 2.0)
    }

    fn can_see(&self, stage: &Stage) -> bool {
        let Some(prey) = stage.scene.prey else {
            return false;
        };
        let at = self.position();
        if self.state != State::Spotted
            && !is_in_view(stage.scene.camera, at, 0.0)
            && distance_squared(at, prey.center) > SIGHT_SQUARED
        {
            return false;
        }
        let way = prey.center - at;
        let side = with_length(vec2(0.0 - way.y, way.x), 2.0);
        !solid_between(stage.world, at + side, prey.center + side)
            && !solid_between(stage.world, at - side, prey.center - side)
    }

    fn find_way(&mut self, stage: &Stage) {
        self.path_target = self.target;
        self.path_index = 0;
        self.path = find_path(stage.world, stage.room, self.position(), self.goal());
    }

    /// The speed that takes it to its goal, straight if it knows no way.
    fn way(&mut self, speed: f32) -> Vec2 {
        let at = self.position();
        let goal = self.goal();
        let Some(path) = &self.path else {
            return with_length(goal - at, speed);
        };
        while let Some(corner) = path.get(self.path_index) {
            if distance_squared(at, *corner) >= 36.0 {
                return with_length(*corner - at, speed);
            }
            self.path_index += 1;
        }
        Vec2::ZERO
    }

    /// It hurries after a player, all the more when they are far.
    fn hurry(&self, speed: f32, scene: &Scene) -> f32 {
        match scene.prey {
            Some(prey) if distance_squared(self.position(), prey.center) > FAR_SQUARED => {
                speed * 3.0
            }
            Some(_) => speed * 1.5,
            None => speed,
        }
    }

    // Its states

    fn enter(&mut self, state: State, stage: &mut Stage) {
        // Only its routine ends a regeneration, through `State::Returned`.
        if self.state == state || (self.is_regenerating() && state != State::Returned) {
            return;
        }
        let from = std::mem::replace(&mut self.state, state);
        match from {
            State::Skidding => self.image_facing = self.facing,
            State::Regenerating => self.voice("seeker_revive", stage.effects),
            _ => {}
        }
        self.start_routine();
        let at = self.position();
        match state {
            State::Patrol => {
                if !self.choose_patrol(stage) {
                    self.state = State::Idle;
                    self.start_routine();
                }
                self.patrol_wait = 0.0;
            }
            State::Spotted => {
                self.voice("seeker_aggro", stage.effects);
                if let Some(prey) = stage.scene.prey {
                    self.turn(prey.position.x - at.x, Some(&SPOT));
                }
                self.lose_timer = LOSE_PLAYER_TIME;
                self.turn_delay = 1.0;
            }
            State::Attack => {
                stage.sound("event:/game/05_mirror_temple/seeker_dash", at);
                self.winds_up = true;
                self.attack_speed = WIND_UP_SPEED;
                self.speed = with_length(self.goal() - at, WIND_UP_SPEED);
            }
            State::Skidding => {
                stage.sound("event:/game/05_mirror_temple/seeker_dash_turn", at);
                self.skids_hard = false;
                self.turn(-self.facing as f32, None);
            }
            _ => {}
        }
    }

    fn start_routine(&mut self) {
        self.routine = Routine {
            running: self.state != State::Patrol,
            wait: 0.0,
            step: 0,
        };
    }

    fn voice(&self, name: &'static str, effects: &mut Vec<Effect>) {
        let event = match name {
            "seeker_aggro" => "event:/game/05_mirror_temple/seeker_aggro",
            "seeker_booped" => "event:/game/05_mirror_temple/seeker_booped",
            _ => "event:/game/05_mirror_temple/seeker_revive",
        };
        effects.push(Effect::Voice { by: self.id, event });
    }

    /// Someone jumped on it. This happens during the player's update, so there
    /// is no stage to enter the state with.
    fn regenerate(&mut self, effects: &mut Vec<Effect>) {
        if self.state == State::Skidding {
            self.image_facing = self.facing;
        }
        self.state = State::Regenerating;
        self.start_routine();
        effects.push(Effect::Sound {
            event: "event:/game/general/thing_booped",
            position: self.position(),
        });
        self.voice("seeker_booped", effects);
        self.play(&TAKE_HIT);
    }

    fn stun(&mut self) {
        if self.state != State::Stunned {
            if self.state == State::Skidding {
                self.image_facing = self.facing;
            }
            self.state = State::Stunned;
            self.start_routine();
        }
    }

    /// One tick of its state, which may lead to another.
    fn think(&mut self, stage: &mut Stage) {
        let next = match self.state {
            State::Idle => self.idle(stage),
            State::Patrol => self.patrol(stage),
            State::Spotted => self.stalk(stage),
            State::Attack => self.attack(stage),
            State::Stunned => {
                self.brake(STUN_ACCEL, stage.scene.delta);
                State::Stunned
            }
            State::Skidding => self.skid(stage),
            State::Regenerating => {
                self.speed.x = approach(self.speed.x, 0.0, STUN_ACCEL * stage.scene.delta);
                self.brake(STUN_ACCEL, stage.scene.delta);
                State::Regenerating
            }
            State::Returned => State::Returned,
        };
        self.enter(next, stage);
        if self.routine.running {
            self.follow_routine(stage);
        }
    }

    fn brake(&mut self, accel: f32, delta: f32) {
        self.speed = approach_point(self.speed, Vec2::ZERO, accel * delta);
    }

    fn idle(&mut self, stage: &Stage) -> State {
        if self.sees_player {
            return State::Spotted;
        }
        let mut speed = Vec2::ZERO;
        if self.has_spotted && distance_squared(self.position(), self.goal()) > 64.0 {
            speed = self.way(self.hurry(IDLE_SPEED, &stage.scene));
        }
        if speed == Vec2::ZERO {
            speed = vec2(self.sway[0].value() * 6.0, self.sway[1].value() * 6.0);
        }
        self.speed = approach_point(self.speed, speed, IDLE_ACCEL * stage.scene.delta);
        if length_squared(self.speed) > 400.0 {
            self.turn(self.speed.x, None);
        }
        if self.image_facing == self.facing {
            self.play(&IDLE);
        }
        State::Idle
    }

    fn patrol(&mut self, stage: &mut Stage) -> State {
        if self.sees_player {
            return State::Spotted;
        }
        if self.patrol_wait > 0.0 {
            self.patrol_wait -= stage.scene.delta;
            if self.patrol_wait <= 0.0 {
                let goes_on = self.choose_patrol(stage);
                return if goes_on { State::Patrol } else { State::Idle };
            }
        } else if distance_squared(self.position(), self.target) < 144.0 {
            self.patrol_wait = PATROL_WAIT;
        }
        let speed = self.way(self.hurry(PATROL_SPEED, &stage.scene));
        self.speed = approach_point(self.speed, speed, CHASE_ACCEL * stage.scene.delta);
        if length_squared(self.speed) > 100.0 {
            self.turn(self.speed.x, None);
        }
        if self.image_facing == self.facing {
            self.play(&SEARCH);
        }
        State::Patrol
    }

    /// Sets out for a patrol point, one of those nearest the player but not one
    /// that it is at. Returns false if there is none.
    fn choose_patrol(&mut self, stage: &Stage) -> bool {
        let Some(prey) = stage.scene.prey else {
            return false;
        };
        let at = self.position();
        let mut nearest: Vec<(f32, Vec2)> = Vec::new();
        for node in &self.nodes {
            if distance_squared(at, *node) < 576.0 {
                continue;
            }
            let far = distance_squared(*node, prey.center);
            // Of two as far, the one listed first goes first.
            let place = nearest.partition_point(|other| other.0 <= far);
            nearest.insert(place, (far, *node));
        }
        // The original counts how often a point made it into the best three,
        // but that only falls short of three when there are fewer.
        nearest.truncate(PATROL_CHOICES);
        if nearest.is_empty() {
            return false;
        }
        self.target = nearest[self.random.below(nearest.len())].1;
        self.find_way(stage);
        true
    }

    fn stalk(&mut self, stage: &Stage) -> State {
        let delta = stage.scene.delta;
        if self.sees_player {
            self.lose_timer = LOSE_PLAYER_TIME;
        } else {
            self.lose_timer -= delta;
            if self.lose_timer < 0.0 {
                return State::Idle;
            }
        }
        let mut speed = self.way(self.hurry(SPOTTED_SPEED, &stage.scene));
        let (at, goal) = (self.position(), self.goal());
        // From above and near, it comes down beside the player.
        if distance_squared(at, goal) < 2500.0 && at.y < goal.y {
            let mut course = angle(speed);
            if at.y < goal.y - 2.0 {
                course = calc::angle_lerp(course, FRAC_PI_2, 0.5);
            }
            speed = from_angle(course, SPOTTED_SPEED);
            let side = sign(at.x - self.target.x);
            let beside = vec2(side as f32 * 48.0, 0.0);
            if (at.x - self.target.x).abs() < 36.0
                && !is_blocked(stage.world, at + beside)
                && !is_blocked(stage.world, self.target + beside)
            {
                speed.x = side as f32 * 60.0;
            }
        }
        self.speed = approach_point(self.speed, speed, CHASE_ACCEL * delta);
        self.turn_delay -= delta;
        if self.turn_delay <= 0.0 {
            self.turn(self.speed.x, Some(&SPOTTED));
        }
        State::Spotted
    }

    fn can_attack(&self, world: &World) -> bool {
        let at = self.position();
        let aim = normalized(self.goal() - at);
        let side = sign(self.target.x - at.x) as f32;
        (at.y - self.target.y).abs() <= 24.0
            && (at.x - self.target.x).abs() >= 16.0
            && aim.y.abs() <= 0.5
            && !is_blocked(world, vec2(at.x + side * 24.0, at.y))
    }

    fn attack(&mut self, stage: &mut Stage) -> State {
        if self.winds_up {
            return State::Attack;
        }
        let Scene { time, delta, .. } = stage.scene;
        let at = self.position();
        let aim = normalized(self.goal() - at);
        if dot(normalized(self.speed), aim) < 0.4 {
            return State::Skidding;
        }
        self.attack_speed = approach(self.attack_speed, ATTACK_SPEED, ATTACK_ACCEL * delta);
        let course = turn_towards(angle(self.speed), angle(aim), ATTACK_TURN * delta);
        let speed = from_angle(course, self.speed.length());
        self.speed = with_length(speed, self.attack_speed);
        if calc::scene_interval(time, delta, 0.04) {
            let behind = normalized(self.speed * -1.0);
            stage.effects.push(Effect::Particles {
                kind: ParticleKind::Attack,
                count: 2,
                position: at + behind * 4.0,
                range: vec2(4.0, 4.0),
                angle: Some(angle(behind)),
            });
        }
        if calc::scene_interval(time, delta, 0.06) {
            stage.effects.push(Effect::Trail { by: self.id });
        }
        State::Attack
    }

    fn skid(&mut self, stage: &Stage) -> State {
        let accel = if self.skids_hard {
            STRONG_SKID_ACCEL
        } else {
            SKID_ACCEL
        };
        self.brake(accel, stage.scene.delta);
        if length_squared(self.speed) >= 400.0 {
            State::Skidding
        } else if self.sees_player {
            State::Spotted
        } else {
            State::Idle
        }
    }

    fn follow_routine(&mut self, stage: &mut Stage) {
        if self.routine.wait > 0.0 {
            self.routine.wait -= stage.scene.delta;
            return;
        }
        let step = self.routine.step;
        self.routine.step += 1;
        let at = self.position();
        // How long to wait before the next step, or `None` after the last. A
        // step that enters another state returns, as that has a routine of its
        // own. To wait for just a tick, the original leaves the spent wait as it
        // is.
        let wait = match (self.state, step) {
            (State::Idle, 0) => {
                if self.nodes.is_empty() || !self.has_spotted {
                    None
                } else if distance_squared(at, self.goal()) > 64.0 {
                    self.routine.step = 0;
                    Some(self.routine.wait)
                } else {
                    Some(0.3)
                }
            }
            (State::Idle, _) => return self.enter(State::Patrol, stage),
            (State::Spotted, 0) => Some(0.2),
            (State::Spotted, _) => {
                if self.can_attack(stage.world) {
                    return self.enter(State::Attack, stage);
                }
                Some(self.routine.wait)
            }
            (State::Attack, 0) => {
                self.turn(self.target.x - at.x, Some(&WIND_UP));
                Some(0.3)
            }
            (State::Attack, _) => {
                self.winds_up = false;
                self.attack_speed = ATTACK_START_SPEED;
                self.speed = with_length(self.goal() - at, ATTACK_START_SPEED);
                if self.speed.x != 0.0 {
                    self.facing = sign(self.speed.x);
                    self.image_facing = self.facing;
                }
                None
            }
            (State::Stunned, 0) => Some(0.8),
            (State::Skidding, 0) => Some(0.08),
            (State::Skidding, _) => {
                self.skids_hard = true;
                None
            }
            (State::Regenerating, 0) => Some(1.0),
            (State::Regenerating, 1) => {
                self.shaking = true;
                Some(0.2)
            }
            (State::Regenerating, 2) => {
                self.play(&PULSE);
                Some(0.5)
            }
            (State::Regenerating, 3) => {
                self.play(&RECOVER);
                stage.shockwaves.push(Shockwave {
                    position: at,
                    picture: Picture::new(&SHOCKWAVE),
                });
                Some(0.15)
            }
            (State::Regenerating, _) => {
                self.burst(stage);
                return self.enter(State::Returned, stage);
            }
            (State::Returned, 0) => Some(0.3),
            (State::Stunned | State::Returned, _) => return self.enter(State::Idle, stage),
            (State::Patrol, _) => None,
        };
        self.routine.running = wait.is_some();
        self.routine.wait = wait.unwrap_or(0.0);
    }

    /// Blows away what is near as it comes back.
    fn burst(&mut self, stage: &mut Stage) {
        let at = self.position();
        let Scene { prey, theo, .. } = stage.scene;
        if let Some(prey) = prey.filter(|prey| !prey.dead)
            && circle_overlaps_rect(at, BLAST_RADIUS, prey.hitbox)
            && !solid_between(stage.world, at, prey.center)
        {
            stage.effects.push(Effect::LaunchPlayer { from: at });
        }
        if let Some(theo) = theo
            && circle_overlaps(at, BLAST_RADIUS, theo.x - 4.0, theo.y - 10.0, (8.0, 10.0))
            && !solid_between(stage.world, at, vec2(theo.x, theo.y - 5.0))
        {
            stage.effects.push(Effect::LaunchTheo { from: at });
        }
        stage.break_blocks(at, |block| circle_overlaps_rect(at, BLAST_RADIUS, block));
        for (index, switch) in stage.scene.switches.iter().enumerate() {
            let corner = vec2(switch.x - 8.0, switch.y - 8.0);
            if circle_overlaps(at, BLAST_RADIUS, corner.x, corner.y, (16.0, 16.0)) {
                stage.effects.push(Effect::SwitchTouched { index });
            }
        }
        for radius in [(12.0, 36.0), (24.0, 48.0), (36.0, 60.0)] {
            stage.effects.push(Effect::Burst {
                position: at,
                seconds: 0.4,
                radius,
                strength: 0.5,
            });
        }
        ring(
            ParticleKind::Regenerate,
            at,
            (12, 18),
            stage.random,
            stage.effects,
        );
        self.shaking = false;
        self.shake_timer = 0.0;
        self.shake = Vec2::ZERO;
    }

    // Its tick

    fn update(&mut self, stage: &mut Stage) {
        let delta = stage.scene.delta;
        self.light = approach(self.light, 1.0, delta * 2.0);
        stage.set_barriers(true);
        self.stretch.x = approach(self.stretch.x, 1.0, 2.0 * delta);
        self.stretch.y = approach(self.stretch.y, 1.0, 2.0 * delta);
        self.sees_player = !self.is_regenerating() && self.can_see(stage);
        if self.sees_player
            && let Some(prey) = stage.scene.prey
        {
            self.has_spotted = true;
            self.target = prey.center;
        }
        if self.path_target != self.target {
            self.find_way(stage);
        }

        self.update_shake(&stage.scene, stage.random);
        self.think(stage);
        for sway in &mut self.sway {
            sway.update(delta);
        }
        self.animate(delta);
        self.wiggle.update(delta);
        self.body.tick(delta);

        let step = self.speed.x * delta;
        if let Some(hit) = self.body.move_by(stage.world, Axis::X, step) {
            self.hit_wall(Some(hit), stage);
        }
        let step = self.speed.y * delta;
        if self.body.move_by(stage.world, Axis::Y, step).is_some() {
            self.hit_floor();
        }
        self.stay_in(stage);
        for (index, switch) in stage.scene.switches.iter().enumerate() {
            let area = Rect::new(switch.x as i32 - 8, switch.y as i32 - 8, 16, 16);
            if area.overlaps(self.body.rect) && is_in_view(stage.scene.camera, *switch, 10.0) {
                stage.effects.push(Effect::SwitchTouched { index });
            }
        }
        self.lid = match self.state {
            State::Attack if self.speed.x > 0.0 => (-10, 16),
            State::Attack if self.speed.y < 0.0 => (-6, 16),
            _ => (-6, 12),
        };
        stage.set_barriers(false);
    }

    /// The edges of the room are walls, though the top one is 8 pixels up.
    fn stay_in(&mut self, stage: &mut Stage) {
        let room = stage.room;
        let rect = &mut self.body.rect;
        if rect.x < room.x && self.speed.x < 0.0 {
            rect.x = room.x;
            self.hit_wall(None, stage);
        } else if rect.right() > room.right() && self.speed.x > 0.0 {
            rect.x = room.right() - rect.width;
            self.hit_wall(None, stage);
        }
        let rect = &mut self.body.rect;
        if rect.y < room.y - 8 && self.speed.y < 0.0 {
            rect.y = room.y - 8;
            self.hit_floor();
        } else if rect.bottom() > room.bottom() && self.speed.y > 0.0 {
            rect.y = room.bottom() - rect.height;
            self.hit_floor();
        }
    }

    /// It ran into a wall, or into the edge of the room if there is no hit.
    fn hit_wall(&mut self, hit: Option<Hit>, stage: &mut Stage) {
        if self.state == State::Attack && hit.is_some() {
            // Slips past a corner of up to four pixels.
            let side = sign(self.speed.x);
            for y in [4, -4] {
                let is_open = stage
                    .world
                    .solid_at(self.body.rect.offset(side, y))
                    .is_none();
                if is_open && self.body.move_exact(stage.world, Axis::Y, y).is_none() {
                    return;
                }
            }
        }
        let is_charging = matches!(self.state, State::Attack | State::Skidding);
        if is_charging && self.speed.x.abs() >= SLAM_SPEED {
            self.slam(hit, stage);
        } else {
            self.speed.x *= -0.2;
        }
    }

    fn hit_floor(&mut self) {
        self.speed.y *= if self.state == State::Attack {
            -0.6
        } else {
            -0.2
        };
    }

    fn slam(&mut self, hit: Option<Hit>, stage: &mut Stage) {
        let at = self.position();
        let side = sign(self.speed.x);
        // The edge of the room has no direction, and counts as a wall on the
        // left.
        let on_right = hit.is_some_and(|hit| hit.target.x > self.body.rect.x);
        stage.effects.push(Effect::Particles {
            kind: ParticleKind::HitWall,
            count: 12,
            position: vec2(at.x + if on_right { 3.0 } else { -3.0 }, at.y),
            range: vec2(0.0, 4.0),
            angle: Some(if on_right { PI } else { 0.0 }),
        });
        let platform = hit.and_then(|hit| match hit.surface {
            Surface::Platform(id) => Some(id),
            Surface::Terrain => None,
        });
        if let Some(id) = platform
            && stage.machinery.kind(id) == SolidKind::DashSwitch
        {
            stage.machinery.press(stage.world, id, (side, 0));
        }
        let (x, y) = self.at();
        let reach = Rect::new(x - 3 + side, y - 7, 6, 14);
        stage.break_blocks(at, |block| block.overlaps(reach));
        stage.effects.push(Effect::Shake {
            direction: vec2(side as f32, 0.0),
        });
        stage.effects.push(Effect::Rumble);
        self.speed.x = side as f32 * -100.0;
        self.speed.y *= 0.4;
        self.stretch = vec2(0.6, 1.4);
        self.shaking = true;
        self.shake_timer = 0.5;
        self.wiggle.start();
        self.stun();
        let barrier = platform.filter(|id| stage.barriers.contains(id));
        if let Some(id) = barrier {
            stage.effects.push(Effect::BarrierHit(id));
            stage.sound("event:/game/05_mirror_temple/seeker_hit_lightwall", at);
        } else {
            stage.sound("event:/game/05_mirror_temple/seeker_hit_normal", at);
        }
    }

    // Others

    /// What happens if the player touches the box to jump on, or else the box
    /// it attacks with.
    fn meet(&self, on_lid: bool, hurtbox: Rect, center: Vec2) -> Option<Contact> {
        let attack = self.attack_area();
        let area = if on_lid { self.lid_area() } else { attack };
        if self.is_regenerating() || !area.overlaps(hurtbox) {
            return None;
        }
        Some(if !attack.overlaps(hurtbox) && on_lid {
            Contact::Stomp {
                top: attack.y as f32,
            }
        } else if self.state == State::Stunned {
            let lid = self.lid_area();
            Contact::Shove {
                from: vec2(
                    lid.x as f32 + lid.width as f32 / 2.0,
                    lid.y as f32 + lid.height as f32 / 2.0,
                ),
            }
        } else {
            Contact::Bite {
                direction: normalized(center - self.position()),
            }
        })
    }

    /// What the contact does to it. `center` is where that left the player.
    fn react(&mut self, contact: Contact, center: Vec2, effects: &mut Vec<Effect>) {
        match contact {
            Contact::Bite { .. } => {}
            Contact::Shove { from } => {
                self.speed = with_length(from - center, 100.0);
                self.wiggle.start();
            }
            Contact::Stomp { .. } => {
                let middle = self.position() + vec2(0.0, 2.0);
                effects.push(Effect::Freeze(0.15));
                self.speed = with_length(middle - center, 200.0);
                self.regenerate(effects);
                self.stretch = vec2(1.4, 0.6);
                effects.push(Effect::Particles {
                    kind: ParticleKind::Stomp,
                    count: 8,
                    position: middle - vec2(0.0, 5.0),
                    range: vec2(6.0, 3.0),
                    angle: None,
                });
            }
        }
    }

    /// Gets out of the way of a solid that moved into it, or is crushed.
    fn pushed(&mut self, world: &mut World, id: PlatformId, axis: Axis, from: Rect, to: Rect) {
        if !self.body.rect.overlaps(to) {
            return;
        }
        let push = match axis {
            Axis::X if to.x > from.x => to.right() - self.body.rect.x,
            Axis::X => to.x - self.body.rect.right(),
            Axis::Y if to.y > from.y => to.bottom() - self.body.rect.y,
            Axis::Y => to.y - self.body.rect.bottom(),
        };
        let set_collidable = |world: &mut World, collidable| {
            if let Some(platform) = world.platform_mut(id) {
                platform.collidable = collidable;
            }
        };
        set_collidable(world, false);
        let hit = self.body.move_exact(world, axis, push);
        set_collidable(world, true);
        if let Some(hit) = hit {
            match world.squeeze_out(self.body.rect, hit.target, (3, 3)) {
                Some(rect) => self.body.rect = rect,
                None => self.crushed = true,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// A room of them
// ---------------------------------------------------------------------------

/// One room's seekers.
#[derive(Clone)]
pub struct Seekers {
    seekers: Vec<Seeker>,
    statues: Vec<Statue>,
    shockwaves: Vec<Shockwave>,
    dread: Dread,
    room: Rect,
    /// The seed of each seeker's patrol.
    seed: i32,
    barriers: Vec<PlatformId>,
    blocks: Vec<PlatformId>,
    /// For what is only seen.
    random: Random,
    effects: Vec<Effect>,
}

impl Seekers {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        tour.all("seeker", self.seekers.iter_mut().map(|seeker| &mut seeker.body));
    }

    /// `prey` is the player as the room appears: at the spawn point, or still
    /// in the room they come from.
    pub fn load(room: &Room, world: &World, prey: Option<Prey>, dread: Dread) -> Seekers {
        let bounds = room.bounds;
        let place = |at: crate::maps::Point| vec2(bounds.x as f32 + at.x, bounds.y as f32 + at.y);
        // The game sums the letters of the room's name.
        let seed = room.name.encode_utf16().map(i32::from).sum();
        // Neither kind ever moves, so its place in the map tells its platform.
        let find = |name: &str| {
            let entities = room.entities.iter().filter(|entity| entity.name == name);
            let found = entities.filter_map(|entity| {
                let at = place(entity.position);
                let area = Rect::new(at.x as i32, at.y as i32, entity.width, entity.height);
                let mut platforms = world.platforms().iter();
                platforms.find(|it| it.kind == PlatformKind::Solid && it.rect == area)
            });
            found.map(|platform| platform.id).collect::<Vec<_>>()
        };
        let mut seekers = Seekers {
            seekers: Vec::new(),
            statues: Vec::new(),
            shockwaves: Vec::new(),
            dread,
            room: Rect::new(bounds.x, bounds.y, bounds.width, bounds.height),
            seed,
            barriers: find("seekerBarrier"),
            blocks: find("templeCrackedBlock"),
            random: Random::new(seed),
            effects: Vec::new(),
        };
        for (id, entity) in room.entities.iter().enumerate() {
            let (id, position) = (id as u32, place(entity.position));
            let nodes = entity.nodes.iter().copied().map(place).collect();
            match entity.name.as_str() {
                "seeker" => {
                    let seeker = Seeker::new(id, position, nodes, seed, prey);
                    seekers.seekers.push(seeker);
                }
                "seekerStatue" => {
                    let hatch = entity.attributes.text("hatch");
                    let waits = hatch.is_some_and(|it| it.eq_ignore_ascii_case("PlayerRightOfX"));
                    seekers.statues.push(Statue {
                        position,
                        id,
                        hatch: if waits {
                            Hatch::PlayerRightOfX
                        } else {
                            Hatch::Distance
                        },
                        nodes,
                        picture: Picture::new(&STATUE),
                        crumbles_in: None,
                    });
                }
                _ => {}
            }
        }
        seekers
    }

    pub fn seekers(&self) -> &[Seeker] {
        &self.seekers
    }

    pub fn statues(&self) -> &[Statue] {
        &self.statues
    }

    pub fn shockwaves(&self) -> &[Shockwave] {
        &self.shockwaves
    }

    /// What to pass on to the next room.
    pub fn dread(&self) -> Dread {
        self.dread
    }

    pub fn time_rate(&self) -> f32 {
        self.dread.time_rate
    }

    /// Everything that happened since the last call, in order.
    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    /// What `Holdables` needs to let Theo's crystal hit them, or be knocked out
    /// of the player's hands.
    pub fn touchables(&self) -> impl Iterator<Item = Touchable> + '_ {
        let solid = self.seekers.iter().filter(|it| !it.is_regenerating());
        solid.map(|seeker| Touchable::Seeker {
            id: seeker.id,
            attack: seeker.attack_area(),
            center: seeker.position(),
            speed_x: seeker.speed.x,
            vulnerable: true,
            charging: matches!(seeker.state, State::Attack | State::Skidding),
        })
    }

    /// The crystal hit the seeker with this `id`: `Holdables`' `SeekerHit`.
    pub fn struck(&mut self, id: u32, speed: Vec2) {
        let mut seekers = self.seekers.iter_mut();
        if let Some(seeker) = seekers.find(|it| it.id == id && !it.is_regenerating()) {
            seeker.stun();
            seeker.speed = speed;
            seeker.wiggle.start();
        }
    }

    /// The first part of a tick.
    pub fn before_player(&mut self, scene: &Scene) {
        for statue in self.statues.extract_if(.., |statue| statue.is_hatched()) {
            let nodes = statue.nodes;
            let mut seeker = Seeker::new(statue.id, statue.position, nodes, self.seed, scene.prey);
            seeker.light = 0.0;
            self.seekers.push(seeker);
        }
        let (random, effects) = (&mut self.random, &mut self.effects);
        for statue in &mut self.statues {
            if statue.picture.step(scene.delta) {
                if statue.is_hatching() {
                    statue.picture = Picture::new(&IDLE);
                    continue;
                }
                statue.picture.frame = 0;
            }
            if let Some(left) = &mut statue.crumbles_in {
                *left -= scene.delta;
                if *left <= 0.0 {
                    statue.crumbles_in = None;
                    let at = statue.position;
                    ring(ParticleKind::BreakOut, at, (12, 20), random, effects);
                }
            }
            let is_near = scene.prey.is_some_and(|prey| match statue.hatch {
                Hatch::Distance => (prey.position - statue.position).length() < 220.0,
                Hatch::PlayerRightOfX => prey.position.x > statue.position.x + 32.0,
            });
            if is_near && !statue.is_hatching() {
                let position = statue.position;
                ring(ParticleKind::BreakOut, position, (12, 20), random, effects);
                statue.picture = Picture::new(&HATCH);
                statue.crumbles_in = Some(0.8);
                let event = "event:/game/05_mirror_temple/seeker_statue_break";
                effects.push(Effect::Sound { event, position });
            }
        }
    }

    /// Updates time and the screen, once Theo's crystal has moved but before the
    /// player does. The original adds what does this when the chapter begins,
    /// before any player, so it always goes by where the last tick left them.
    pub fn spread_dread(&mut self, scene: &Scene) {
        self.dread.update(&self.seekers, scene, &mut self.random);
    }

    /// Lets the player bump into them, right after they moved.
    pub fn touch<W: player::World>(&mut self, player: &mut Player, world: &mut W) {
        for seeker in &mut self.seekers {
            for on_lid in [false, true] {
                if player.death().is_some() {
                    return;
                }
                let hurtbox = from_player(player.hurtbox());
                player.touch(|player| {
                    let Some(contact) = seeker.meet(on_lid, hurtbox, player.center()) else {
                        return;
                    };
                    match contact {
                        Contact::Bite { direction } => {
                            player.die(direction);
                        }
                        Contact::Shove { from } => player.point_bounce(world, from),
                        Contact::Stomp { top } => player.bounce(world, top),
                    }
                    seeker.react(contact, player.center(), &mut self.effects);
                });
            }
        }
    }

    /// The last part of a tick.
    pub fn after_player(&mut self, world: &mut World, machinery: &mut dyn Machinery, scene: &Scene) {
        self.shockwaves
            .retain_mut(|wave| !wave.picture.step(scene.delta));
        let mut stage = Stage {
            scene: *scene,
            world,
            machinery,
            room: self.room,
            barriers: &self.barriers,
            blocks: &self.blocks,
            shockwaves: &mut self.shockwaves,
            random: &mut self.random,
            effects: &mut self.effects,
        };
        for seeker in &mut self.seekers {
            seeker.update(&mut stage);
        }
    }

    /// Pushes and crushes seekers as a solid moves. `world` already has it at
    /// `to`.
    pub fn platform_moved(&mut self, world: &mut World, id: PlatformId, from: Rect, to: Rect) {
        let is_solid = |it: &&crate::solids::Platform| {
            it.kind == PlatformKind::Solid && it.collidable
        };
        if world.platform(id).filter(is_solid).is_none() {
            return;
        }
        // The original moves along one axis and then the other.
        let corner = Rect { x: to.x, ..from };
        for (axis, from, to) in [(Axis::X, from, corner), (Axis::Y, corner, to)] {
            if from == to {
                continue;
            }
            if let Some(platform) = world.platform_mut(id) {
                platform.rect = to;
            }
            for seeker in &mut self.seekers {
                seeker.pushed(world, id, axis, from, to);
            }
        }
        for seeker in self.seekers.iter().filter(|seeker| seeker.crushed) {
            let position = seeker.position();
            self.effects.push(Effect::Crushed { position });
            let event = "event:/game/05_mirror_temple/seeker_death";
            self.effects.push(Effect::Sound { event, position });
        }
        self.seekers.retain(|seeker| !seeker.crushed);
    }
}
