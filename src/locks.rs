//! Keys (`key`) and the doors that they open (`lockBlock`), which the Resort,
//! the Temple, the Summit and Farewell's hub share.
//!
//! [`Keys`] owns one room's, with the keys that follow the player. The doors are
//! solids in the shared [`World`], so call [`Keys::load`] with the room's other
//! platforms. Each tick, unless the game is frozen, paused or in a transition,
//! call [`Keys::update`] once, after the player and the berries have moved.
//! When the player walks out, hand [`Keys::leave`]'s [`Followers`] to the next
//! room. After a death, load with [`Arrival::Spawn`] instead: the session knows
//! which keys the player holds.
//!
//! What a key or a door changes in the session comes back as [`Effect::Taken`]
//! and [`Effect::Spent`], for [`Session::collect_key`] and [`Session::use_key`].
//! A door counts as open from [`Effect::Spent`] on, 1.2 seconds after the key
//! sets off and well before it stops being solid. A player who dies or leaves
//! before that gets the key back and finds the door shut.
//!
//! Order matters here, because the original updates its entities from the back
//! to the front: keys at rest, the player, doors, then the keys that follow.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, FRAC_PI_8, TAU};

use crate::motion::Tour;
use crate::maps::{AIR, Entity, Room, TILE_SIZE};
use crate::player::{DELTA, Vec2, vec2};
use crate::save::{EntityId, Session};
use crate::solids::{PlatformId, PlatformKind, Rect, World};

/// Every map entity name that [`Keys::load`] understands.
pub const HANDLED: [&str; 2] = ["key", "lockBlock"];

/// Something for the caller to do. All positions are in world pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Sound {
        event: &'static str,
        at: Vec2,
    },
    /// This door's sound. Stop it if [`Keys::leave`] names the door.
    LockSound {
        lock: i32,
        event: &'static str,
        at: Vec2,
    },
    /// Shake the screen for 0.3 seconds.
    Shake,
    /// Call [`Session::collect_key`].
    Taken(EntityId),
    /// Call [`Session::use_key`], and move the music on if asked to.
    Spent {
        key: EntityId,
        lock: EntityId,
        steps_music: bool,
    },
    /// Call `Player::start_cassette_flight`, and play
    /// `event:/game/general/cassette_bubblereturn` in the middle of the view.
    /// Farewell's keys send the player back to the hub like this.
    Fly {
        target: Vec2,
        control: Vec2,
    },
    /// Emit `count` particles within `spread` of `at`. Without an angle they go
    /// where their type says.
    Particles {
        kind: Particle,
        count: u32,
        at: Vec2,
        spread: Vec2,
        angle: Option<f32>,
    },
}

/// The original's particle types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Particle {
    /// `Key.P_Shimmer`
    Shimmer,
    /// `Key.P_Collect`
    Collect,
    /// `Key.P_Insert`
    Insert,
    /// `LockBlock.P_Appear`
    Appear,
}

/// An image to draw, centred on `at`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Picture {
    /// The map ID of the key or door.
    pub id: i32,
    pub path: &'static str,
    pub image: usize,
    pub at: Vec2,
    pub angle: f32,
    pub scale: f32,
    pub depth: i32,
}

/// The living player, whether or not they are in control.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Visitor {
    /// `Player::place` from before this tick's move, which is what followers
    /// go by.
    pub was_at: Vec2,
    /// `Player::hurtbox` after the move. `None` in `State::CassetteFlight`, in
    /// which the player touches nothing.
    pub hurtbox: Option<Rect>,
}

/// How the player comes into a room.
#[derive(Clone, Debug)]
pub enum Arrival {
    /// They start, continue or respawn here, at this `Player::place`.
    Spawn(Vec2),
    /// They walk in, with what [`Keys::leave`] of the last room returned.
    Transition(Followers),
}

/// The keys that trail the player from one room to the next, and the doors that
/// still fly open behind them.
#[derive(Clone, Debug, Default)]
pub struct Followers {
    keys: Vec<Key>,
    trail: Vec<Vec2>,
    doors: Vec<Lock>,
}

// Images

#[derive(Debug, PartialEq)]
struct Animation {
    path: &'static str,
    first: usize,
    count: usize,
    /// Seconds for each image.
    delay: f32,
    loops: bool,
}

const fn animation(
    path: &'static str,
    (first, count): (usize, usize),
    delay: f32,
    loops: bool,
) -> Animation {
    Animation {
        path,
        first,
        count,
        delay,
        loops,
    }
}

static KEY_IDLE: Animation = animation("collectables/key/idle", (0, 14), 0.1, true);
static KEY_ENTER: Animation = animation("collectables/key/enter", (0, 8), 0.1, false);

/// The original's `Sprite`, as far as keys and doors need it.
#[derive(Clone, Debug)]
struct Sprite {
    animation: &'static Animation,
    /// False once an animation that does not loop has shown its last image.
    playing: bool,
    index: usize,
    timer: f32,
    rate: f32,
}

impl Sprite {
    fn new(animation: &'static Animation) -> Sprite {
        Sprite {
            animation,
            playing: true,
            index: 0,
            timer: 0.0,
            rate: 1.0,
        }
    }

    /// Starts an animation, unless it runs already.
    fn play(&mut self, animation: &'static Animation) {
        if self.animation != animation || !self.playing {
            let rate = self.rate;
            *self = Sprite {
                rate,
                ..Sprite::new(animation)
            };
        }
    }

    fn update(&mut self) {
        if !self.playing {
            return;
        }
        self.timer = (wide(self.timer) + wide(DELTA) * wide(self.rate)) as f32;
        if self.timer < self.animation.delay {
            return;
        }
        self.timer -= self.animation.delay;
        self.index += 1;
        if self.index == self.animation.count {
            if self.animation.loops {
                self.index = 0;
            } else {
                self.index -= 1;
                self.playing = false;
            }
        }
    }
}

/// The images and the sound of one kind of door.
#[derive(Debug)]
struct Look {
    name: &'static str,
    /// Unless the map names another.
    sound: &'static str,
    idle: Animation,
    appear: Option<Animation>,
    open: Animation,
    burst: Animation,
}

const fn plain_look(name: &'static str, path: &'static str, sound: &'static str) -> Look {
    Look {
        name,
        sound,
        idle: animation(path, (0, 1), 0.1, true),
        appear: None,
        open: animation(path, (0, 10), 0.06, false),
        burst: animation(path, (10, 9), 0.06, false),
    }
}

const MOON_DOOR: &str = "objects/door/moonDoor";

static LOOKS: [Look; 4] = [
    plain_look(
        "wood",
        "objects/door/lockdoor",
        "event:/game/03_resort/key_unlock",
    ),
    plain_look(
        "temple_a",
        "objects/door/lockdoorTempleA",
        "event:/game/05_mirror_temple/key_unlock_light",
    ),
    plain_look(
        "temple_b",
        "objects/door/lockdoorTempleB",
        "event:/game/05_mirror_temple/key_unlock_dark",
    ),
    Look {
        name: "moon",
        sound: "event:/game/03_resort/key_unlock",
        idle: animation(MOON_DOOR, (11, 14), 0.08, true),
        appear: Some(animation(MOON_DOOR, (0, 11), 0.05, false)),
        open: animation(MOON_DOOR, (25, 8), 0.06, false),
        burst: animation(MOON_DOOR, (33, 11), 0.06, false),
    },
];

/// The sounds that maps name with `unlock_sfx`. Only Farewell's hub does.
const NAMED_SOUNDS: [(&str, &str); 5] = [
    (
        "game_10_key_unlock_1",
        "event:/new_content/game/10_farewell/key_unlock_1",
    ),
    (
        "game_10_key_unlock_2",
        "event:/new_content/game/10_farewell/key_unlock_2",
    ),
    (
        "game_10_key_unlock_3",
        "event:/new_content/game/10_farewell/key_unlock_3",
    ),
    (
        "game_10_key_unlock_4",
        "event:/new_content/game/10_farewell/key_unlock_4",
    ),
    (
        "game_10_key_unlock_5",
        "event:/new_content/game/10_farewell/key_unlock_5",
    ),
];

// Arithmetic. The original works out a whole expression in 64 bits and rounds
// what it stores or passes on to 32.

fn wide(value: f32) -> f64 {
    f64::from(value)
}

fn cube(t: f32) -> f32 {
    (wide(t) * wide(t) * wide(t)) as f32
}

/// The point part of the way along a curve bent towards `control`.
fn curve(from: Vec2, to: Vec2, control: Vec2, part: f32) -> Vec2 {
    let rest = 1.0 - part;
    from * ((wide(rest) * wide(rest)) as f32)
        + control * ((2.0 * wide(rest) * wide(part)) as f32)
        + to * ((wide(part) * wide(part)) as f32)
}

fn center(rect: Rect) -> Vec2 {
    vec2(
        rect.x as f32 + rect.width as f32 / 2.0,
        rect.y as f32 + rect.height as f32 / 2.0,
    )
}

/// Counts down by a tick. Whether it is over.
fn count_down(seconds: &mut f32) -> bool {
    *seconds -= DELTA;
    *seconds <= 0.0
}

// Keys

/// Seconds before a key that was just taken moves, and before it starts the
/// flight back.
const FOLLOW_DELAY: f32 = 0.5;
const FLIGHT_DELAY: f32 = 0.3;
const FLIGHT_TIME: f32 = 1.0;
const ENTER_TIME: f32 = 0.3;
const TURN_TIME: f32 = 0.3;
const SETTLE_TIME: f32 = 0.2;
/// The resting image that faces the door.
const FACING_LOCK: usize = 4;
const SHIMMER_INTERVAL: f32 = 0.1;
const WIGGLE_TIME: f32 = 0.4;
const WIGGLES_PER_SECOND: f32 = 4.0;

/// Points on the player's path, how far apart they are at least, and how many
/// there are between two followers. Berries go by the same.
const TRAIL_LENGTH: usize = 350;
const TRAIL_SPACING: f32 = 3.0;
const TRAIL_INTERVAL: f32 = 0.02;
const FOLLOWER_GAP: usize = 5;

const FRONT: i32 = -1_000_000;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hold {
    /// Where the map puts it.
    Resting,
    Following,
    /// Its door has counted it, so the player no longer has it.
    Spent,
}

/// What a door does with a key. Steps that wait for an animation end a tick
/// before the next begins, as the original's nested coroutines do.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Use {
    Start,
    Flying,
    /// In front of the door, until its image is the right way round.
    Facing,
    Turn,
    Turning,
    Settle,
    In,
}

#[derive(Clone, Copy, Debug)]
enum Motion {
    Flight { from: Vec2, to: Vec2 },
    Turn,
}

#[derive(Clone, Debug)]
struct Key {
    id: EntityId,
    position: Vec2,
    hold: Hold,
    /// Seconds before it goes after the player.
    delay: f32,
    sprite: Sprite,
    angle: f32,
    /// Seconds into the wiggle, and what is left of it, from 1.
    wiggle: Option<(f32, f32)>,
    scale: f32,
    shimmer: f32,
    /// On its way into a door.
    using: Option<Use>,
    motion: Option<(Motion, f32)>,
    /// Where the player flies once they have taken it: target and control.
    nodes: Option<(Vec2, Vec2)>,
    /// Seconds until then. The first tick only starts the wait.
    flight: Option<Option<f32>>,
    /// The berries that the player already had, which go ahead of it.
    behind: Vec<EntityId>,
}

impl Key {
    fn new(id: EntityId, position: Vec2, hold: Hold) -> Key {
        Key {
            id,
            position,
            hold,
            delay: FOLLOW_DELAY,
            sprite: Sprite::new(&KEY_IDLE),
            angle: 0.0,
            wiggle: None,
            scale: 1.0,
            shimmer: 0.0,
            using: None,
            motion: None,
            nodes: None,
            flight: None,
            behind: Vec::new(),
        }
    }

    /// One tick of what a door does with it. `wait` is that routine's.
    fn enter(&mut self, step: Use, target: Vec2, wait: &mut f32, effects: &mut Vec<Effect>) {
        let next = match step {
            Use::Start => {
                self.wiggle = Some((0.0, 1.0));
                let flight = Motion::Flight {
                    from: self.position,
                    to: target,
                };
                self.motion = Some((flight, FLIGHT_TIME));
                Use::Flying
            }
            Use::Flying if self.motion.is_none() => Use::Facing,
            Use::Facing if self.sprite.index == FACING_LOCK => {
                self.shimmer = f32::INFINITY;
                self.scatter(16, FRAC_PI_8, effects);
                self.sprite.play(&KEY_ENTER);
                *wait = ENTER_TIME;
                Use::Turn
            }
            Use::Turn => {
                self.motion = Some((Motion::Turn, TURN_TIME));
                Use::Turning
            }
            Use::Turning if self.motion.is_none() => Use::Settle,
            Use::Settle => {
                *wait = SETTLE_TIME;
                Use::In
            }
            Use::In => {
                self.scatter(8, FRAC_PI_4, effects);
                self.using = None;
                return;
            }
            _ => return,
        };
        self.using = Some(next);
    }

    fn scatter(&self, count: usize, angle: f32, effects: &mut Vec<Effect>) {
        effects.extend((0..count).map(|index| Effect::Particles {
            kind: Particle::Insert,
            count: 1,
            at: self.position,
            spread: Vec2::ZERO,
            angle: Some(angle * index as f32),
        }));
    }

    fn update(&mut self, visitor: Option<&Visitor>, effects: &mut Vec<Effect>) {
        if self.hold != Hold::Resting && self.delay > 0.0 {
            self.delay -= DELTA;
        }
        self.sprite.update();
        self.update_wiggle();
        if count_down(&mut self.shimmer) {
            self.shimmer = SHIMMER_INTERVAL;
            effects.push(Effect::Particles {
                kind: Particle::Shimmer,
                count: 1,
                at: self.position,
                spread: vec2(6.0, 6.0),
                angle: None,
            });
        }
        self.start_flight(visitor, effects);
        self.update_motion();
    }

    fn update_wiggle(&mut self) {
        let Some((phase, left)) = &mut self.wiggle else {
            return;
        };
        *phase = (wide(*phase) + wide(TAU * WIGGLES_PER_SECOND) * wide(DELTA)) as f32;
        *left = (wide(*left) - wide(1.0 / WIGGLE_TIME) * wide(DELTA)) as f32;
        *left = left.max(0.0);
        self.scale = 1.0 + phase.cos() * *left * 0.35;
        if *left == 0.0 {
            self.wiggle = None;
        }
    }

    /// A player who dies first stays where they are.
    fn start_flight(&mut self, visitor: Option<&Visitor>, effects: &mut Vec<Effect>) {
        match &mut self.flight {
            None => {}
            Some(wait @ None) => *wait = Some(FLIGHT_DELAY),
            Some(Some(wait)) if *wait > 0.0 => *wait -= DELTA,
            Some(_) => {
                self.flight = None;
                if let (Some((target, control)), Some(_)) = (self.nodes, visitor) {
                    effects.push(Effect::Fly { target, control });
                }
            }
        }
    }

    fn update_motion(&mut self) {
        let Some((motion, left)) = &mut self.motion else {
            return;
        };
        let is_over = count_down(left);
        let left = left.max(0.0);
        match *motion {
            Motion::Flight { from, to } => {
                // Fast at first.
                let part = 1.0 - cube(1.0 - (1.0 - left / FLIGHT_TIME));
                let above = (from + to) * 0.5 + vec2(0.0, -48.0);
                self.position = curve(from, to, above, part);
                self.sprite.rate = (1.0 + wide(part) * 2.0) as f32;
            }
            Motion::Turn => self.angle = cube(1.0 - left / TURN_TIME) * FRAC_PI_2,
        }
        if is_over {
            self.motion = None;
        }
    }

    /// As it follows the player out of a room, whatever it was about to open.
    fn give_back(&mut self) {
        self.using = None;
        self.motion = None;
        self.wiggle = None;
        self.scale = 1.0;
        self.angle = 0.0;
        self.sprite.rate = 1.0;
        self.sprite.play(&KEY_IDLE);
    }
}

// Doors

const LOCK_SIZE: i32 = 32;
const LOCK_DEPTH: i32 = -9000;
/// How near the player has to come to its middle.
const REACH: f32 = 60.0;
/// Seconds until the key counts as spent.
const SPENT_AFTER: f32 = 1.2;
const APPEAR_TIME: f32 = 0.25;

/// As for [`Use`], a step that waits for an animation ends a tick early.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Shut,
    /// A key is on its way. The first tick only makes the sound.
    Taking,
    Spending,
    /// The key has yet to turn.
    Turning,
    Opening,
    Burst,
    Bursting,
    Remove,
    Gone,
}

#[derive(Clone, Debug)]
struct Lock {
    id: EntityId,
    platform: PlatformId,
    rect: Rect,
    look: &'static Look,
    sound: Option<&'static str>,
    steps_music: bool,
    sprite: Sprite,
    step: Step,
    /// Seconds before the next step, and the same for the key's own steps.
    wait: f32,
    key_wait: f32,
    /// The key on its way in.
    key: Option<EntityId>,
    /// Seconds until the dust, as it appears.
    dust: Option<f32>,
}

impl Lock {
    fn load(id: EntityId, entity: &Entity, (x, y): (i32, i32), world: &mut World) -> Lock {
        let name = entity.attributes.text("sprite").unwrap_or("wood".into());
        // The game has no other kinds.
        let look = LOOKS.iter().find(|look| look.name == name);
        let look = look.unwrap_or(&LOOKS[0]);
        let named = entity.attributes.text("unlock_sfx").unwrap_or_default();
        let sound = match named.trim() {
            "" => Some(look.sound),
            handle => NAMED_SOUNDS
                .iter()
                .find(|(name, _)| *name == handle)
                .map(|(_, event)| *event),
        };
        let rect = Rect::new(x, y, LOCK_SIZE, LOCK_SIZE);
        Lock {
            id,
            platform: world.add_solid(rect),
            rect,
            look,
            sound,
            steps_music: entity.attributes.bool("stepMusicProgress") == Some(true),
            sprite: Sprite::new(&look.idle),
            step: Step::Shut,
            wait: 0.0,
            key_wait: 0.0,
            key: None,
            dust: None,
        }
    }

    fn is_near(&self, hurtbox: Rect) -> bool {
        let Vec2 { x, y } = center(self.rect);
        let near = vec2(
            x.clamp(hurtbox.x as f32, hurtbox.right() as f32) - x,
            y.clamp(hurtbox.y as f32, hurtbox.bottom() as f32) - y,
        );
        near.x * near.x + near.y * near.y < REACH * REACH
    }

    /// Whether nothing solid but the door itself is in the way.
    fn is_seen_from(&self, world: &World, from: Vec2) -> bool {
        let to = center(self.rect);
        !terrain_crosses(world, from, to)
            && !world.platforms().iter().any(|platform| {
                platform.kind == PlatformKind::Solid
                    && platform.collidable
                    && platform.id != self.platform
                    && line_meets_rect(platform.rect, from, to)
            })
    }

    /// Whether its key is through with it. From here on it needs nothing from the
    /// room, and a room change does not stop it.
    fn is_opening(&self) -> bool {
        matches!(
            self.step,
            Step::Opening | Step::Burst | Step::Bursting | Step::Remove
        )
    }

    fn update(&mut self, keys: &mut [Key], world: &mut World, effects: &mut Vec<Effect>) {
        self.sprite.update();
        // The key's own steps start a tick after the door's and come after them.
        let was_using = self.step != Step::Taking;
        let key = keys
            .iter_mut()
            .find(|key| Some(&key.id) == self.key.as_ref());
        self.take_step(key.as_deref(), world, effects);
        if let Some(key) = key {
            if self.step == Step::Turning && key.hold == Hold::Following {
                key.hold = Hold::Spent;
            }
            if self.key_wait > 0.0 {
                self.key_wait -= DELTA;
            } else if was_using && let Some(step) = key.using {
                let target = center(self.rect) + vec2(0.0, 2.0);
                key.enter(step, target, &mut self.key_wait, effects);
            }
        }
        if let Some(wait) = &mut self.dust
            && count_down(wait)
        {
            self.dust = None;
            self.raise_dust(world, effects);
        }
    }

    fn take_step(&mut self, key: Option<&Key>, world: &mut World, effects: &mut Vec<Effect>) {
        if self.wait > 0.0 {
            self.wait -= DELTA;
            return;
        }
        match self.step {
            Step::Taking => {
                if let Some(event) = self.sound {
                    effects.push(Effect::LockSound {
                        lock: self.id.id,
                        event,
                        at: center(self.rect),
                    });
                }
                self.wait = SPENT_AFTER;
                self.step = Step::Spending;
            }
            Step::Spending => {
                let key = self.key.clone().expect("a door takes a key first");
                effects.push(Effect::Spent {
                    key,
                    lock: self.id.clone(),
                    steps_music: self.steps_music,
                });
                self.step = Step::Turning;
            }
            Step::Turning if key.is_none_or(|key| key.using.is_none()) => {
                if let Some(platform) = world.platform_mut(self.platform) {
                    platform.collidable = false;
                }
                self.sprite.play(&self.look.open);
                self.step = Step::Opening;
            }
            Step::Opening if !self.sprite.playing => self.step = Step::Burst,
            Step::Burst => {
                effects.push(Effect::Shake);
                self.sprite.play(&self.look.burst);
                self.step = Step::Bursting;
            }
            Step::Bursting if !self.sprite.playing => self.step = Step::Remove,
            Step::Remove => self.step = Step::Gone,
            _ => {}
        }
    }

    fn raise_dust(&self, world: &World, effects: &mut Vec<Effect>) {
        let beside = self.rect.offset(-1, 0);
        let is_blocked = world.terrain().overlaps(beside)
            || world.platforms().iter().any(|platform| {
                platform.kind == PlatformKind::Solid
                    && platform.collidable
                    && platform.id != self.platform
                    && platform.rect.overlaps(beside)
            });
        if !is_blocked {
            let corner = vec2(self.rect.x as f32, self.rect.y as f32);
            for (x, angle) in [(3.0, std::f32::consts::PI), (29.0, 0.0)] {
                effects.push(Effect::Particles {
                    kind: Particle::Appear,
                    count: 16,
                    at: corner + vec2(x, 16.0),
                    spread: vec2(2.0, 10.0),
                    angle: Some(angle),
                });
            }
        }
        effects.push(Effect::Shake);
    }
}

/// Whether terrain is in the way of a line. The original walks the tiles with
/// Bresenham's algorithm and so passes some corners that the line cuts.
fn terrain_crosses(world: &World, from: Vec2, to: Vec2) -> bool {
    let tile = 1.0 / TILE_SIZE as f32;
    let (mut from, mut to) = (from * tile, to * tile);
    let is_steep = (to.y - from.y).abs() > (to.x - from.x).abs();
    if is_steep {
        from = vec2(from.y, from.x);
        to = vec2(to.y, to.x);
    }
    if from.x > to.x {
        (from, to) = (to, from);
    }
    let slope = (to.y - from.y).abs() / (to.x - from.x);
    let step = if from.y < to.y { 1 } else { -1 };
    let mut across = from.y.floor() as i32;
    let mut error = 0.0;
    for along in from.x.floor() as i32..=to.x.floor() as i32 {
        let (x, y) = if is_steep {
            (across, along)
        } else {
            (along, across)
        };
        if world.terrain().tile(x, y) != AIR {
            return true;
        }
        error += slope;
        if error >= 0.5 {
            across += step;
            error -= 1.0;
        }
    }
    false
}

fn line_meets_rect(rect: Rect, from: Vec2, to: Vec2) -> bool {
    let (left, top) = (rect.x as f32, rect.y as f32);
    let (right, bottom) = (rect.right() as f32, rect.bottom() as f32);
    // On which sides of the rect a point is: left, right, above, below.
    let sides = |at: Vec2| [at.x < left, at.x >= right, at.y < top, at.y >= bottom];
    let (start, end) = (sides(from), sides(to));
    if start == [false; 4] || end == [false; 4] {
        return true;
    }
    let edges = [
        (vec2(left, top), vec2(left, bottom)),
        (vec2(right, top), vec2(right, bottom)),
        (vec2(left, top), vec2(right, top)),
        (vec2(left, bottom), vec2(right, bottom)),
    ];
    let is_beside = start.iter().zip(end).any(|(start, end)| *start && end);
    !is_beside
        && (0..4).any(|side| {
            let (a, b) = edges[side];
            (start[side] || end[side]) && lines_cross(a, b, from, to)
        })
}

fn lines_cross(a: Vec2, b: Vec2, from: Vec2, to: Vec2) -> bool {
    let cross = |u: Vec2, v: Vec2| (wide(u.x) * wide(v.y) - wide(u.y) * wide(v.x)) as f32;
    let (edge, line, between) = (b - a, to - from, from - a);
    let area = cross(edge, line);
    area != 0.0
        && (0.0..=1.0).contains(&(cross(between, line) / area))
        && (0.0..=1.0).contains(&(cross(between, edge) / area))
}

/// The keys and doors of one room, with the keys that follow the player.
#[derive(Clone, Debug, Default)]
pub struct Keys {
    /// Those that the player has or had come first, in the order in which they
    /// took them.
    keys: Vec<Key>,
    locks: Vec<Lock>,
    /// Doors of the last room that still open. They go when the room change ends.
    leaving: Vec<Lock>,
    /// Where the player has been, latest first.
    trail: Vec<Vec2>,
    /// Entities of the same depth update in the order in which they came. A
    /// player who walks in was there before the room's keys.
    player_first: bool,
}

impl Keys {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        tour.all("key", self.keys.iter_mut().map(|key| &mut key.position));
    }

    /// Creates a room's keys and adds its doors to `world`, except those that
    /// the session has done with.
    pub fn load(room: &Room, session: &Session, world: &mut World, arrival: Arrival) -> Keys {
        let mut loaded = match arrival {
            Arrival::Transition(followers) => Keys {
                keys: followers.keys,
                locks: Vec::new(),
                leaving: followers.doors,
                trail: followers.trail,
                player_first: true,
            },
            Arrival::Spawn(player) => {
                // Behind the player, who faces the middle of the room. No room
                // where a key can be held turns them otherwise.
                let faces_left = player.x > (room.bounds.x + room.bounds.width / 2) as f32;
                let back = if faces_left { 12.0 } else { -12.0 };
                let at = player + vec2(back, -8.0);
                let held = session.keys.iter();
                Keys {
                    keys: held
                        .map(|id| Key::new(id.clone(), at, Hold::Following))
                        .collect(),
                    ..Keys::default()
                }
            }
        };
        for entity in &room.entities {
            let id = EntityId::new(&room.name, entity.id);
            if session.do_not_load.contains(&id) {
                continue;
            }
            let (left, top) = (room.bounds.x as f32, room.bounds.y as f32);
            let in_world = |x: f32, y: f32| vec2(left + x, top + y);
            let at = in_world(entity.position.x, entity.position.y);
            match entity.name.as_str() {
                "key" => {
                    let mut key = Key::new(id, at, Hold::Resting);
                    if let [control, target, ..] = entity.nodes[..] {
                        key.nodes =
                            Some((in_world(target.x, target.y), in_world(control.x, control.y)));
                    }
                    loaded.keys.push(key);
                }
                "lockBlock" => {
                    let corner = (at.x as i32, at.y as i32);
                    loaded.locks.push(Lock::load(id, entity, corner, world));
                }
                _ => {}
            }
        }
        loaded
    }

    /// The player walks out. Returns the keys that go along, and the map IDs of
    /// the doors whose sound stops. A key that no door has counted yet follows
    /// again.
    pub fn leave(self) -> (Followers, Vec<i32>) {
        let is_early =
            |lock: &&Lock| matches!(lock.step, Step::Taking | Step::Spending | Step::Turning);
        let hushed = self.locks.iter().filter(is_early).map(|it| it.id.id);
        let hushed = hushed.collect();
        let mut keys = self.keys;
        keys.retain(|key| key.hold == Hold::Following);
        keys.iter_mut().for_each(Key::give_back);
        let followers = Followers {
            keys,
            trail: self.trail,
            doors: self.locks.into_iter().filter(Lock::is_opening).collect(),
        };
        (followers, hushed)
    }

    /// Runs one tick. `clock` is the level's, in seconds, with this tick. Pass
    /// `None` for the visitor once the player is dead. `train` names the berries
    /// that follow the player, so that keys keep their place among them.
    pub fn update(
        &mut self,
        world: &mut World,
        clock: f32,
        visitor: Option<&Visitor>,
        train: &[EntityId],
    ) -> Vec<Effect> {
        self.leaving.clear();
        let mut effects = Vec::new();
        let mut done = Vec::new();
        if !self.player_first {
            let resting = self.keys.iter_mut().filter(|key| key.hold == Hold::Resting);
            for key in resting {
                key.update(visitor, &mut effects);
                done.push(key.id.clone());
            }
        }
        if let Some(visitor) = visitor {
            self.pull(visitor.was_at, clock, train);
            if let Some(hurtbox) = visitor.hurtbox {
                self.touch(hurtbox, train, &mut effects);
                self.try_locks(world, hurtbox);
            }
        }
        for lock in &mut self.locks {
            lock.update(&mut self.keys, world, &mut effects);
        }
        for key in self.keys.iter_mut().filter(|key| !done.contains(&key.id)) {
            key.update(visitor, &mut effects);
        }
        // A door that is done with its key no longer asks for it.
        self.keys
            .retain(|key| key.hold != Hold::Spent || key.using.is_some());
        self.locks.retain(|lock| {
            let stays = lock.step != Step::Gone;
            if !stays {
                world.remove(lock.platform);
            }
            stays
        });
        effects
    }

    /// A tick of a room change, for doors that already open.
    pub fn update_transition(&mut self, world: &mut World) -> Vec<Effect> {
        let mut effects = Vec::new();
        let doors = self.locks.iter_mut().chain(&mut self.leaving);
        for lock in doors.filter(|lock| lock.is_opening()) {
            lock.update(&mut [], world, &mut effects);
        }
        effects
    }

    /// Draws the followers towards their places on the player's path.
    fn pull(&mut self, was_at: Vec2, clock: f32, train: &[EntityId]) {
        let target = was_at + vec2(0.0, -8.0);
        let is_due = crate::runtime::calc::scene_interval(clock, DELTA, TRAIL_INTERVAL);
        let has_moved = |last: &Vec2| (target - *last).length() >= TRAIL_SPACING;
        if is_due && self.trail.first().is_none_or(has_moved) {
            self.trail.insert(0, target);
            self.trail.truncate(TRAIL_LENGTH);
        }
        let pull = 1.0 - wide(0.01).powf(wide(DELTA)) as f32;
        let followers = self
            .keys
            .iter_mut()
            .filter(|key| key.hold == Hold::Following);
        for (index, key) in followers.enumerate() {
            let berries = key.behind.iter().filter(|id| train.contains(id)).count();
            let place = self.trail.get((berries + index + 1) * FOLLOWER_GAP);
            if let Some(&place) = place
                && key.delay <= 0.0
                && matches!(key.using, None | Some(Use::Start))
            {
                key.position = key.position + (place - key.position) * pull;
            }
        }
    }

    fn touch(&mut self, hurtbox: Rect, train: &[EntityId], effects: &mut Vec<Effect>) {
        for index in 0..self.keys.len() {
            let key = &mut self.keys[index];
            let (x, y) = (key.position.x as i32, key.position.y as i32);
            if key.hold != Hold::Resting || !Rect::new(x - 6, y - 6, 12, 12).overlaps(hurtbox) {
                continue;
            }
            key.hold = Hold::Following;
            key.behind = train.to_vec();
            key.wiggle = Some((0.0, 1.0));
            key.scale = 1.35;
            key.flight = key.nodes.is_some().then_some(None);
            effects.push(Effect::Particles {
                kind: Particle::Collect,
                count: 10,
                at: key.position,
                spread: vec2(3.0, 3.0),
                angle: None,
            });
            effects.push(Effect::Sound {
                event: "event:/game/general/key_get",
                at: key.position,
            });
            effects.push(Effect::Taken(key.id.clone()));
            // Behind those that follow already.
            let held = self.keys[..index].iter();
            let place = held.filter(|key| key.hold != Hold::Resting).count();
            self.keys[place..=index].rotate_right(1);
        }
    }

    /// Sends a key to each door that the player is near and can see.
    fn try_locks(&mut self, world: &World, hurtbox: Rect) {
        for lock in &mut self.locks {
            if lock.step != Step::Shut || !lock.is_near(hurtbox) {
                continue;
            }
            let mut keys = self.keys.iter_mut();
            let is_free = |key: &&mut Key| key.hold == Hold::Following && key.using.is_none();
            let Some(key) = keys.find(is_free) else {
                return;
            };
            if lock.is_seen_from(world, center(hurtbox)) {
                key.using = Some(Use::Start);
                lock.key = Some(key.id.clone());
                lock.step = Step::Taking;
            }
        }
    }

    /// Whether a door of this room has yet to count its key. Until none has,
    /// the bubble in Farewell's hub does not lead on.
    pub fn is_locked(&self) -> bool {
        let is_shut = |step| matches!(step, Step::Shut | Step::Taking | Step::Spending);
        self.locks.iter().any(|lock| is_shut(lock.step))
    }

    /// A door of Farewell's hub comes out of nowhere, for
    /// `farewell::Action::AppearLock`. Call it before [`Keys::update`]. Until
    /// then `Farewell::hides_lock` says not to draw it.
    pub fn appear(&mut self, id: i32) {
        let lock = self.locks.iter_mut().find(|lock| lock.id.id == id);
        if let Some(lock) = lock
            && let Some(appear) = &lock.look.appear
        {
            lock.sprite.play(appear);
            lock.dust = Some(APPEAR_TIME);
        }
    }

    /// Where the keys are, each of which gives off light until it is used.
    pub fn lights(&self) -> impl Iterator<Item = Vec2> + '_ {
        self.keys.iter().map(|key| key.position)
    }

    /// What to draw, the furthest back first.
    pub fn pictures(&self) -> impl Iterator<Item = Picture> {
        let picture = |id: &EntityId, sprite: &Sprite, at, depth| Picture {
            id: id.id,
            path: sprite.animation.path,
            image: sprite.animation.first + sprite.index,
            at,
            angle: 0.0,
            scale: 1.0,
            depth,
        };
        let keys = move |is_held: bool, depth| {
            let keys = self.keys.iter();
            keys.filter(move |key| (key.hold != Hold::Resting) == is_held)
                .map(move |key| Picture {
                    angle: key.angle,
                    scale: key.scale,
                    ..picture(&key.id, &key.sprite, key.position, depth)
                })
        };
        let locks = self.locks.iter().chain(&self.leaving);
        let locks = locks.filter(|it| it.step != Step::Gone);
        let locks = locks.map(move |it| picture(&it.id, &it.sprite, center(it.rect), LOCK_DEPTH));
        keys(false, 0).chain(locks).chain(keys(true, FRONT))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_door_goes_on_opening_through_a_room_change() {
        let mut world = World::default();
        let rect = Rect::new(0, 0, LOCK_SIZE, LOCK_SIZE);
        let look = &LOOKS[0];
        let mut lock = |id, step| Lock {
            id: EntityId::new("a", id),
            platform: world.add_solid(rect),
            rect,
            look,
            sound: None,
            steps_music: false,
            sprite: Sprite::new(&look.open),
            step,
            wait: 0.0,
            key_wait: 0.0,
            key: None,
            dust: None,
        };
        let keys = Keys {
            locks: vec![lock(1, Step::Shut), lock(2, Step::Opening)],
            ..Keys::default()
        };
        let (followers, _) = keys.leave();
        let mut world = World::default();
        let mut keys = Keys {
            leaving: followers.doors,
            ..Keys::default()
        };
        assert_eq!(keys.pictures().map(|it| it.id).collect::<Vec<_>>(), [2]);
        let mut shaken = 0;
        for _ in 0..90 {
            let effects = keys.update_transition(&mut world);
            shaken += effects.iter().filter(|it| **it == Effect::Shake).count();
        }
        assert_eq!((shaken, keys.pictures().count()), (1, 0));
    }
}
