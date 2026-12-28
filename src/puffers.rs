//! Farewell's pufferfish (`eyebomb`). They bob in place, puff up when the player
//! comes near, and blow up when the player gets below them or into their side.
//! From above the player bounces off and knocks them down, and springs throw
//! them. Two and a half seconds after they blow up they are back.
//!
//! [`Puffers`] owns one room's. The caller implements [`Stage`]. Each tick,
//! unless the game is frozen:
//!
//! 1. call [`Puffers::before_player`];
//! 2. call [`Player::update`];
//! 3. call [`Puffers::touch`], unless the player is dead or in
//!    [`State::CassetteFlight`];
//! 4. call [`Puffers::update`].
//!
//! Each of these can throw the player, which leaves an `Event::Freeze` with
//! them. Deal with it in the same tick, as the original does.
//!
//! Whenever a platform has moved, call [`Puffers::platform_moved`]. While a
//! transition runs, call nothing: the fish of the new room wait for its end.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use crate::entities::Direction;
use crate::geometry::solid_between;
use crate::maps::{Entity, Room};
use crate::player::{self, DELTA, Player, PlayerInput, State, Vec2, vec2};
use crate::solids::{PlatformId, PlatformKind, Rect, World};
use crate::runtime::Random;

/// Every map entity name that [`Puffers::load`] understands.
pub const HANDLED: [&str; 1] = ["eyebomb"];

/// What the player moves through, and the platforms in it. A blast needs both:
/// walls stop it, and throwing the player can make them let go of things.
pub trait Stage: player::World {
    fn solids(&mut self) -> &mut World;
}

/// Something for the caller to do. All positions are in world pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Sound {
        event: &'static str,
        position: Vec2,
    },
    /// The spring at `index` of those passed in threw a fish. Its sound has an
    /// effect of its own. Play its animation, and set off the platform it is
    /// fixed to.
    SpringBounced {
        index: usize,
    },
    /// A fish blew up. The player has been thrown already.
    Exploded(Blast),
}

/// An explosion. It shakes the screen for the usual time, and bends the picture
/// in three rings that take 0.4 seconds and start at an opacity of 0.5. They
/// grow from 12 to 36, 24 to 48 and 36 to 60 pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Blast {
    pub at: Vec2,
    /// Where `Seeker.P_Regen` particles start, and the angle they fly at.
    pub sparks: Vec<(Vec2, f32)>,
}

impl Blast {
    const RADIUS: f32 = 40.0;

    /// Whether it reaches this area. It turns on touch switches, breaks cracked
    /// blocks and pushes floating debris, even through walls.
    pub fn reaches(&self, area: Rect) -> bool {
        circle_overlaps(self.at, Blast::RADIUS, area)
    }

    /// Whether it throws Theo's crystal, for `Holdables::explode_theo`.
    pub fn throws(&self, world: &World, area: Rect, center: Vec2) -> bool {
        self.reaches(area) && !solid_between(world, self.at, center)
    }
}

// Arithmetic. The original works out a whole expression in 64 bits and rounds
// what it stores or passes on to 32. That decides on which tick things happen.

fn wide(value: f32) -> f64 {
    f64::from(value)
}

fn approach(value: f32, target: f32, step: f32) -> f32 {
    if value > target {
        (value - step).max(target)
    } else {
        (value + step).min(target)
    }
}

fn approach_point(value: Vec2, target: Vec2, step: f32) -> Vec2 {
    let way = target - value;
    let length = way.length();
    if value == target || length < step {
        return target;
    }
    value + way * (1.0 / length) * step
}

/// How far `value` is from `from` to `to`, from 0 to 1.
fn part(value: f32, from: f32, to: f32) -> f32 {
    ((wide(value) - wide(from)) / (wide(to) - wide(from))).clamp(0.0, 1.0) as f32
}

fn cube_in_out(t: f32) -> f32 {
    let cube = |t: f64| t * t * t;
    let t = wide(t);
    if t <= 0.5 {
        (cube(t * 2.0) / 2.0) as f32
    } else {
        (1.0 - cube(2.0 - t * 2.0) / 2.0) as f32
    }
}

fn toward(angle: f32) -> Vec2 {
    let (sin, cos) = wide(angle).sin_cos();
    vec2(cos as f32, sin as f32)
}

fn angle_of(way: Vec2) -> f32 {
    wide(way.y).atan2(wide(way.x)) as f32
}

/// The angle between two directions, from 0 to half a turn.
fn angle_between(a: f32, b: f32) -> f32 {
    let turn = (b - a).rem_euclid(TAU);
    turn.min(TAU - turn)
}

/// From 0 up to but not including 1.
fn fraction(random: &mut Random) -> f32 {
    (f64::from(random.next()) * (1.0 / f64::from(i32::MAX))) as f32
}

// Collision between pixels. A fish starts to bob at a random height, and keeps
// the fraction of a pixel that gives it for good.

/// A box whose edges may lie between pixels.
#[derive(Clone, Copy, Debug)]
struct Area {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl Area {
    fn around(at: Vec2, x: f32, y: f32, width: f32, height: f32) -> Area {
        Area {
            left: at.x + x,
            top: at.y + y,
            right: at.x + (x + width),
            bottom: at.y + (y + height),
        }
    }

    fn overlaps(self, rect: Rect) -> bool {
        self.left < rect.right() as f32
            && self.right > rect.x as f32
            && self.top < rect.bottom() as f32
            && self.bottom > rect.y as f32
    }
}

fn circle_overlaps(center: Vec2, radius: f32, rect: Rect) -> bool {
    let nearest = vec2(
        center.x.clamp(rect.x as f32, rect.right() as f32),
        center.y.clamp(rect.y as f32, rect.bottom() as f32),
    );
    let (x, y) = (
        wide(center.x) - wide(nearest.x),
        wide(center.y) - wide(nearest.y),
    );
    ((x * x + y * y) as f32) < radius * radius
}

// Images

/// An image of the gameplay atlas: its prefix and frame, for `Atlas::frame`.
pub type Image = (&'static str, usize);

/// The animations of `pufferFish` in `Sprites.xml`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Clip {
    Idle,
    Alert,
    Alerted,
    Unalert,
    Explode,
    Hidden,
    Recover,
}

impl Clip {
    /// Its images, how many there are, how long each shows, and what follows.
    fn facts(self) -> (&'static str, usize, f32, Clip) {
        match self {
            Clip::Idle => ("objects/puffer/idle", 12, 0.08, Clip::Idle),
            Clip::Alert => ("objects/puffer/alert", 2, 0.08, Clip::Alerted),
            Clip::Alerted => ("objects/puffer/alerted", 6, 0.08, Clip::Alerted),
            // The same two images backwards.
            Clip::Unalert => ("objects/puffer/alert", 2, 0.08, Clip::Idle),
            Clip::Explode => ("objects/puffer/explode", 10, 0.08, Clip::Hidden),
            Clip::Hidden => ("objects/puffer/hidden", 4, 0.08, Clip::Hidden),
            Clip::Recover => ("objects/puffer/recover", 6, 0.05, Clip::Idle),
        }
    }
}

/// A [`Clip`] being played.
#[derive(Clone, Copy, Debug)]
struct Animation {
    clip: Clip,
    frame: usize,
    timer: f32,
}

impl Animation {
    fn new(clip: Clip) -> Animation {
        Animation {
            clip,
            frame: 0,
            timer: 0.0,
        }
    }

    /// One that plays already goes on.
    fn play(&mut self, clip: Clip) {
        if self.clip != clip {
            *self = Animation::new(clip);
        }
    }

    fn update(&mut self) {
        let (_, length, delay, next) = self.clip.facts();
        self.timer += DELTA;
        if self.timer < delay {
            return;
        }
        self.timer -= delay;
        self.frame += 1;
        if self.frame == length {
            self.frame = 0;
            self.clip = next;
        }
    }

    fn image(&self) -> Image {
        let (path, length, ..) = self.clip.facts();
        match self.clip {
            Clip::Unalert => (path, length - 1 - self.frame),
            _ => (path, self.frame),
        }
    }
}

/// The original's `Wiggler`: a wave that dies down in 0.6 seconds.
#[derive(Clone, Copy, Debug)]
struct Wiggle {
    per_second: f32,
    angle: f32,
    /// From 1 down to 0.
    left: f32,
    value: f32,
}

impl Wiggle {
    const TIME: f32 = 0.6;

    fn new(per_second: f32) -> Wiggle {
        Wiggle {
            per_second,
            angle: 0.0,
            left: 0.0,
            value: 0.0,
        }
    }

    fn start(&mut self) {
        (self.angle, self.left, self.value) = (0.0, 1.0, 1.0);
    }

    fn update(&mut self) {
        if self.left <= 0.0 {
            return;
        }
        let turn = wide((wide(TAU) * wide(self.per_second)) as f32);
        self.angle = (wide(self.angle) + turn * wide(DELTA)) as f32;
        let step = wide(1.0 / Wiggle::TIME) * wide(DELTA);
        self.left = ((wide(self.left) - step) as f32).max(0.0);
        self.value = (wide(wide(self.angle).cos() as f32) * wide(self.left)) as f32;
    }
}

// The fish

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mood {
    /// Bobs around its anchor.
    Idle,
    /// Flies off after a knock, and stays where it stops.
    Hit,
    /// Blew up or fell out of the room, and is not back yet.
    Gone,
}

/// The way back to where it started, bent to one side.
#[derive(Clone, Copy, Debug)]
struct Curve {
    from: Vec2,
    bend: Vec2,
    to: Vec2,
}

impl Curve {
    fn at(&self, t: f32) -> Vec2 {
        let rest = 1.0 - t;
        self.from * (rest * rest) + self.bend * (2.0 * rest * t) + self.to * (t * t)
    }

    /// Along eight straight pieces.
    fn length(&self) -> f32 {
        let points = (0..=8).map(|step| self.at(step as f32 / 8.0));
        let ends = points.clone().skip(1);
        points.zip(ends).map(|(a, b)| (b - a).length()).sum()
    }
}

/// How to draw a fish. Its middle goes to `at`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub image: Image,
    pub at: Vec2,
    /// Negative values mirror.
    pub scale: Vec2,
    /// Radians clockwise, after scaling.
    pub angle: f32,
    /// Whether to draw it in black first, a pixel to each of the four sides.
    pub outlined: bool,
    /// The black pixel of the eye that follows the player. It goes on top.
    pub pupil: Option<(i32, i32)>,
}

/// A piece of the ring that shows how close is too close: a white line, one
/// pixel wide and at least as long. It goes between the outline and the fish.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
    pub from: Vec2,
    pub to: Vec2,
    pub alpha: f32,
}

#[derive(Clone, Debug)]
pub struct Puffer {
    pub id: i32,
    /// Its middle, which is seldom on a whole pixel.
    pub position: Vec2,
    /// Movement still owed, less than a pixel on each axis.
    remainder: Vec2,
    mood: Mood,
    start: Vec2,
    anchor: Vec2,
    /// Where the bobbing last left it, to notice when something else moves it.
    bobbed_to: Vec2,
    /// Where it was before it last flew. The player has to be above this to
    /// bounce off.
    flew_from: Vec2,
    /// The angle of its bobbing, up to four turns.
    bob: f32,
    speed: Vec2,
    gone_timer: f32,
    way_back: Curve,
    /// Until it can blow up again, once it is back.
    calm_timer: f32,
    /// Until the player's touch counts again. Touching renews it.
    touch_timer: f32,
    alert_timer: f32,
    /// Below this it is out of the room.
    floor: f32,

    look: Animation,
    /// 1 if it faces right, or -1.
    facing: f32,
    scale: Vec2,
    wobble: Wiggle,
    swell: Wiggle,
    eye_spin: f32,
    /// Where the player last was, and how much the ring shows for them.
    player_at: Vec2,
    player_fade: f32,
}

/// What all fish of a tick share.
struct Tick<'a> {
    input: &'a PlayerInput,
    random: &'a mut Random,
    effects: &'a mut Vec<Effect>,
}

impl Tick<'_> {
    fn sound(&mut self, name: &'static str, position: Vec2) {
        self.effects.push(Effect::Sound {
            event: name,
            position,
        });
    }
}

const BOOP: &str = "event:/new_content/game/10_farewell/puffer_boop";
const EXPAND: &str = "event:/new_content/game/10_farewell/puffer_expand";
const REFORM: &str = "event:/new_content/game/10_farewell/puffer_reform";
const RETURN: &str = "event:/new_content/game/10_farewell/puffer_return";
const SHRINK: &str = "event:/new_content/game/10_farewell/puffer_shrink";
const SPLODE: &str = "event:/new_content/game/10_farewell/puffer_splode";
const SPRING: &str = "event:/game/general/spring";

impl Puffer {
    /// It moves and lies at the player's depth. See [`Puffers::is_over_player`].
    pub const DEPTH: i32 = 0;

    const GONE_TIME: f32 = 2.5;
    /// The last part of that, in which it flies back.
    const RETURN_TIME: f32 = 0.5;
    const DETECT_RADIUS: f32 = 32.0;
    const ALERT_RADIUS: f32 = 60.0;
    const BOBS_PER_SECOND: f32 = 0.5;
    /// How far the wobble turns it.
    const WOBBLE: f32 = 20.0 * (PI / 180.0);
    /// The marks of the ring.
    const MARKS: usize = 28;

    fn new(id: i32, place: Vec2, faces_right: bool, floor: f32, random: &mut Random) -> Puffer {
        let mut puffer = Puffer {
            id,
            position: place,
            remainder: Vec2::ZERO,
            mood: Mood::Idle,
            start: place,
            anchor: place,
            bobbed_to: place,
            flew_from: place,
            bob: 0.0,
            speed: Vec2::ZERO,
            gone_timer: 0.0,
            way_back: Curve {
                from: place,
                bend: place,
                to: place,
            },
            calm_timer: 0.0,
            touch_timer: 0.0,
            alert_timer: 0.0,
            floor,
            look: Animation::new(Clip::Idle),
            facing: if faces_right { 1.0 } else { -1.0 },
            scale: vec2(1.0, 1.0),
            wobble: Wiggle::new(2.5),
            swell: Wiggle::new(2.0),
            eye_spin: 0.0,
            player_at: Vec2::ZERO,
            player_fade: 0.0,
        };
        puffer.set_bob((wide(fraction(random)) * wide(TAU) * 2.0) as f32);
        puffer.position = puffer.bob_target();
        puffer.start = puffer.position;
        puffer.bobbed_to = puffer.position;
        puffer.flew_from = puffer.position;
        puffer
    }

    fn set_bob(&mut self, angle: f32) {
        let turn = wide(PI * 8.0);
        self.bob = ((wide(angle) + turn) % turn) as f32;
    }

    fn bob_target(&self) -> Vec2 {
        let across = wide(self.bob).sin() as f32 * 3.0;
        let along = (wide(self.bob) / 2.0).sin() as f32 * 2.0;
        self.anchor + vec2(across, along)
    }

    fn area_at(at: Vec2) -> Area {
        Area::around(at, -6.0, -5.0, 12.0, 10.0)
    }

    fn top(&self) -> f32 {
        self.position.y - 5.0
    }

    // Movement, a pixel at a time

    fn is_solid_at(world: &World, at: Vec2) -> bool {
        let area = Puffer::area_at(at);
        // The original cuts off the fraction, but only for the terrain.
        let cells = Rect::new(area.left as i32, area.top as i32, 12, 10);
        world.terrain().overlaps(cells)
            || world
                .platforms()
                .iter()
                .any(|it| it.kind == PlatformKind::Solid && it.collidable && area.overlaps(it.rect))
    }

    /// Whether it lands on a one-way platform by going from `from` to `to`.
    fn lands_on_one_way(world: &World, from: Vec2, to: Vec2) -> bool {
        world.platforms().iter().any(|it| {
            it.kind == PlatformKind::OneWay
                && it.collidable
                && Puffer::area_at(to).overlaps(it.rect)
                && !Puffer::area_at(from).overlaps(it.rect)
        })
    }

    /// Moves by whole pixels. Returns whether something was in the way.
    fn step_x(&mut self, world: &World, pixels: i32) -> bool {
        for _ in 0..pixels.abs() {
            let next = self.position + vec2(pixels.signum() as f32, 0.0);
            if Puffer::is_solid_at(world, next) {
                self.remainder.x = 0.0;
                return true;
            }
            self.position = next;
        }
        false
    }

    fn step_y(&mut self, world: &World, pixels: i32) -> bool {
        for _ in 0..pixels.abs() {
            let next = self.position + vec2(0.0, pixels.signum() as f32);
            if Puffer::is_solid_at(world, next)
                || pixels > 0 && Puffer::lands_on_one_way(world, self.position, next)
            {
                self.remainder.y = 0.0;
                return true;
            }
            self.position = next;
        }
        false
    }

    fn move_x(&mut self, world: &World, amount: f32) -> bool {
        let pixels = take_pixels(&mut self.remainder.x, amount);
        self.step_x(world, pixels)
    }

    fn move_y(&mut self, world: &World, amount: f32) -> bool {
        let pixels = take_pixels(&mut self.remainder.y, amount);
        self.step_y(world, pixels)
    }

    fn move_to_x(&mut self, world: &World, x: f32) -> bool {
        self.move_x(world, x - (self.position.x + self.remainder.x))
    }

    fn move_to_y(&mut self, world: &World, y: f32) -> bool {
        self.move_y(world, y - (self.position.y + self.remainder.y))
    }

    /// Falling onto an edge, it slips off by up to two pixels, or bounces.
    fn land(&mut self, world: &World) {
        let is_open = |at: Vec2| {
            let below = at + vec2(0.0, 1.0);
            !Puffer::is_solid_at(world, at)
                && !Puffer::is_solid_at(world, below)
                && !Puffer::lands_on_one_way(world, at, below)
        };
        let mut beside = [-1.0, -2.0, 1.0, 2.0]
            .into_iter()
            .map(|x| self.position + vec2(x, 0.0));
        match beside.find(|at| is_open(*at)) {
            Some(at) => self.position = at,
            None => self.speed.y *= -0.2,
        }
    }

    // Changes of mood

    fn settle(&mut self, tick: &mut Tick) {
        if self.mood == Mood::Gone {
            self.position = self.start;
            self.calm_timer = 0.5;
            self.look.play(Clip::Recover);
            tick.sound(REFORM, self.position);
        }
        self.bobbed_to = self.position;
        self.flew_from = self.position;
        self.anchor = self.position;
        self.speed = Vec2::ZERO;
        self.bob = 0.0;
        self.mood = Mood::Idle;
    }

    fn fly(&mut self, speed: Vec2) {
        self.speed = speed;
        self.mood = Mood::Hit;
        self.wobble.start();
        self.alert();
    }

    /// Puffs up, or stays that way for longer. Returns whether it was calm.
    fn alert(&mut self) -> bool {
        self.alert_timer = 2.0;
        let was_calm = self.look.clip == Clip::Idle;
        if was_calm {
            self.look.play(Clip::Alert);
            self.swell.start();
        }
        was_calm
    }

    fn go(&mut self) {
        let (from, to) = (self.position, self.start);
        let way = to - from;
        let mut bend = from + way * 0.5;
        if (way.x * way.x + way.y * way.y) > 100.0 {
            if way.y.abs() > way.x.abs() {
                bend.x += if from.x > to.x { -24.0 } else { 24.0 };
            } else {
                bend.y += if from.y > to.y { -24.0 } else { 24.0 };
            }
        }
        self.way_back = Curve { from, bend, to };
        self.gone_timer = Puffer::GONE_TIME;
        self.mood = Mood::Gone;
    }

    fn explode<S: Stage>(&mut self, stage: &mut S, player: Option<&mut Player>, tick: &mut Tick) {
        let at = self.position;
        tick.sound(SPLODE, at);
        self.look.play(Clip::Explode);
        if let Some(player) = player
            && circle_overlaps(at, Blast::RADIUS, to_solids(player.hitbox()))
            && !solid_between(stage.solids(), at, player.center())
        {
            player.explode_launch(stage, tick.input, at, false, true);
        }
        tick.effects.push(Effect::Exploded(Blast {
            at,
            sparks: sparks(at, tick.random),
        }));
        self.go();
    }

    // The tick

    fn update<S: Stage>(
        &mut self,
        stage: &mut S,
        player: Option<&mut Player>,
        springs: &[(Rect, Direction)],
        tick: &mut Tick,
    ) {
        self.look.update();
        let step = wide(TAU) * wide(Self::BOBS_PER_SECOND) * wide(DELTA);
        self.set_bob((wide(self.bob) + step) as f32);
        self.wobble.update();
        self.swell.update();
        self.eye_spin = approach(self.eye_spin, 0.0, DELTA * 1.5);
        self.scale = approach_point(self.scale, vec2(1.0, 1.0), DELTA);
        let run = |timer: &mut f32| {
            if *timer > 0.0 {
                *timer -= DELTA;
            }
        };
        run(&mut self.touch_timer);
        run(&mut self.alert_timer);
        if self.mood != Mood::Gone {
            run(&mut self.calm_timer);
        }
        let shown = if player.is_some() { 1.0 } else { 0.0 };
        self.player_fade = approach(self.player_fade, shown, DELTA);
        if let Some(player) = &player {
            self.player_at = player.center();
        }

        match self.mood {
            Mood::Idle => {
                if self.position != self.bobbed_to {
                    self.anchor += self.position - self.bobbed_to;
                }
                let to = self.bob_target();
                self.move_to_x(stage.solids(), to.x);
                self.move_to_y(stage.solids(), to.y);
                self.bobbed_to = self.position;
                if self.is_set_off(stage.solids(), player.as_deref()) {
                    return self.explode(stage, player, tick);
                }
                let near = |player: &&mut Player| {
                    (player.center() - self.position).length() < Self::ALERT_RADIUS
                };
                if player.as_ref().is_some_and(near) {
                    if self.alert() {
                        tick.sound(EXPAND, self.position);
                    }
                } else if self.look.clip == Clip::Alerted && self.alert_timer <= 0.0 {
                    tick.sound(SHRINK, self.position);
                    self.look.play(Clip::Unalert);
                }
                self.meet_springs(stage.solids(), springs, tick);
            }
            Mood::Hit => {
                self.flew_from = self.position;
                if self.move_x(stage.solids(), self.speed.x * DELTA) {
                    self.speed.x *= -0.8;
                }
                let falls = self.speed.y > 0.0;
                if self.move_y(stage.solids(), self.speed.y * DELTA) && falls {
                    self.land(stage.solids());
                }
                self.anchor = self.position;
                self.speed.x = approach(self.speed.x, 0.0, 150.0 * DELTA);
                self.speed = approach_point(self.speed, Vec2::ZERO, 320.0 * DELTA);
                if self.is_set_off(stage.solids(), player.as_deref()) {
                    return self.explode(stage, player, tick);
                }
                if self.top() >= self.floor {
                    self.look.play(Clip::Hidden);
                    return self.go();
                }
                self.meet_springs(stage.solids(), springs, tick);
                if self.speed == Vec2::ZERO {
                    self.remainder = Vec2::ZERO;
                    self.settle(tick);
                }
            }
            Mood::Gone => {
                let before = self.gone_timer;
                self.gone_timer -= DELTA;
                if self.gone_timer <= Self::RETURN_TIME {
                    if before > Self::RETURN_TIME && self.way_back.length() > 8.0 {
                        tick.sound(RETURN, self.position);
                    }
                    let gone = part(self.gone_timer, Self::RETURN_TIME, 0.0);
                    self.position = self.way_back.at(cube_in_out(gone));
                }
                if self.gone_timer <= 0.0 {
                    self.settle(tick);
                }
            }
        }
    }

    /// Whether the player is close, no higher than its belly, and in sight.
    fn is_set_off(&self, world: &World, player: Option<&Player>) -> bool {
        player.is_some_and(|player| {
            let center = player.center();
            self.calm_timer <= 0.0
                && circle_overlaps(
                    self.position,
                    Self::DETECT_RADIUS,
                    to_solids(player.hitbox()),
                )
                && center.y >= self.position.y + 5.0 - 4.0
                && !solid_between(world, self.position, center)
        })
    }

    fn meet_springs(&mut self, world: &World, springs: &[(Rect, Direction)], tick: &mut Tick) {
        for (index, &(rect, direction)) in springs.iter().enumerate() {
            // It meets a larger area than the player does, reaching further
            // away from the wall or floor.
            let (area, middle) = match direction {
                Direction::Up => (Rect::new(rect.x, rect.y - 4, 16, 10), rect.x + 8),
                Direction::Right => (Rect::new(rect.x, rect.y, 12, 16), rect.y + 8),
                Direction::Left => (Rect::new(rect.x - 6, rect.y, 12, 16), rect.y + 8),
                Direction::Down => continue,
            };
            let middle = middle as f32;
            if !Puffer::area_at(self.position).overlaps(area) {
                continue;
            }
            let exact = self.position + self.remainder;
            match direction {
                Direction::Up if self.speed.y >= 0.0 => {
                    self.fly(vec2(0.0, -224.0));
                    self.move_to_x(world, approach(exact.x, middle, 4.0));
                }
                Direction::Right if self.speed.x <= 60.0 => {
                    self.facing = 1.0;
                    self.fly(vec2(280.0, 0.0));
                    self.move_to_y(world, approach(exact.y, middle, 4.0));
                }
                Direction::Left if self.speed.x >= -60.0 => {
                    self.facing = -1.0;
                    self.fly(vec2(-280.0, 0.0));
                    self.move_to_y(world, approach(exact.y, middle, 4.0));
                }
                _ => continue,
            }
            let bottom = vec2(
                area.x as f32 + area.width as f32 / 2.0,
                area.bottom() as f32,
            );
            tick.sound(SPRING, bottom);
            tick.effects.push(Effect::SpringBounced { index });
        }
    }

    /// Runs into the player, who has their hurtbox on.
    fn touch<S: Stage>(&mut self, stage: &mut S, player: &mut Player, tick: &mut Tick) {
        let area = Area::around(self.position, -7.0, -7.0, 14.0, 12.0);
        let hitbox = to_solids(player.hitbox());
        if self.mood == Mood::Gone || self.calm_timer > 0.0 || !area.overlaps(hitbox) {
            return;
        }
        if self.touch_timer <= 0.0 {
            if hitbox.bottom() as f32 > self.flew_from.y + 3.0 {
                self.explode(stage, Some(player), tick);
            } else {
                player.bounce(stage, self.top());
                self.scale = vec2(1.2, 0.8);
                self.fly(vec2(0.0, 200.0));
                tick.sound(BOOP, self.position);
                self.move_to_x(stage.solids(), self.anchor.x);
                self.bob = 0.0;
                self.anchor = self.position;
                self.bobbed_to = self.position;
                self.eye_spin = 1.0;
            }
        }
        self.touch_timer = 0.1;
    }

    // Looks

    fn size(&self) -> Vec2 {
        let size = self.scale * (1.0 + self.swell.value * 0.4);
        vec2(size.x * self.facing, size.y)
    }

    pub fn look(&self) -> Look {
        let scale = self.size();
        let frame = self.look.frame;
        let outlined = match self.look.clip {
            Clip::Hidden => false,
            Clip::Explode => frame <= 1,
            Clip::Recover => frame >= 4,
            _ => true,
        };
        let pupil = (self.look.clip == Clip::Alerted).then(|| {
            let height = if self.facing < 0.0 { -5.0 } else { -4.0 };
            let eye = self.position + vec2(3.0 * scale.x, height * scale.y);
            let sight = self.player_at + vec2(0.0, -4.0) - eye;
            let way = toward(angle_of(sight) + self.eye_spin * TAU * 2.0);
            let down = part(way.y, -1.0, 1.0) * 3.0 - 1.0;
            let at = eye + vec2(way.x.round_ties_even(), down.round_ties_even());
            // Cut off towards zero, as the original's rectangles are.
            (at.x as i32, at.y as i32)
        });
        Look {
            image: self.look.image(),
            at: self.position,
            scale,
            angle: self.wobble.value * Self::WOBBLE,
            outlined,
            pupil,
        }
    }

    /// The ring around its lower half, brightest towards the player. `clock` is
    /// how long the level has run, across rooms.
    pub fn ring(&self, clock: f32) -> Vec<Mark> {
        let away = (self.position - self.player_at).length();
        let fade = self.player_fade * part(away, 128.0, 96.0);
        if fade <= 0.0 || self.mood == Mood::Gone {
            return Vec::new();
        }
        // Seen from above, the player is mirrored below it, but further out.
        let is_above = self.player_at.y < self.position.y;
        let mut sight = self.player_at - self.position;
        if is_above {
            sight = vec2(sight.x * 2.0, sight.y * -0.5);
        }
        let sight = angle_of(sight);
        let drift = (clock * 0.5).sin() * 0.02;
        let mark = |index: usize| {
            let place = index as f32 / Self::MARKS as f32 + drift;
            let angle = place * (PI + PI / 15.0) - PI / 30.0 + self.wobble.value * Self::WOBBLE;
            let off = angle_between(angle, sight);
            let dim = 1.0 - part(off, FRAC_PI_2, PI / 18.0);
            let alpha = (1.0 - dim * dim * dim) * 0.8 * fade;
            let way = toward(angle);
            let mut from = self.position + way * Self::DETECT_RADIUS;
            let length = if index == 0 || index == Self::MARKS - 1 {
                10.0
            } else {
                let wave = (clock * 2.0 + index as f32 * 0.6).sin();
                from += way * if index.is_multiple_of(2) { -wave } else { wave };
                if !is_above && off <= PI / 18.0 {
                    3.0
                } else {
                    0.0
                }
            };
            let to = from + way * -length;
            Mark { from, to, alpha }
        };
        let marks = (0..Self::MARKS).map(mark);
        marks.filter(|mark| mark.alpha > 0.0).collect()
    }
}

/// Adds to a remainder and takes out the whole pixels.
fn take_pixels(remainder: &mut f32, amount: f32) -> i32 {
    *remainder += amount;
    let whole = remainder.round_ties_even();
    *remainder -= whole;
    whole as i32
}

fn to_solids(rect: player::Rect) -> Rect {
    Rect::new(rect.x, rect.y, rect.width, rect.height)
}

/// One every ten degrees. Rounding leaves room for one more at the end.
fn sparks(at: Vec2, random: &mut Random) -> Vec<(Vec2, f32)> {
    let spark = |step: i32| {
        let angle = step as f32 * (PI / 18.0);
        let nudge = (fraction(random) * 2.0 - 1.0) * (PI / 90.0);
        let distance = 12.0 + random.below(6) as f32;
        (at + toward(angle + nudge) * distance, angle)
    };
    (0..=36).map(spark).collect()
}

// The room

/// What [`Puffers::load`] needs to know about the session.
#[derive(Clone, Copy, Debug, Default)]
pub struct Setup {
    /// Whether the player walks in from another room, rather than appearing.
    pub walks_in: bool,
    /// The session's flag `disable_lightning`.
    pub lightning_off: bool,
}

/// One room's pufferfish.
pub struct Puffers {
    fish: Vec<Puffer>,
    /// They share the player's depth, and there the original moves whoever got
    /// that depth first. That is the player only if they walked in, and only
    /// until something draws them at another depth for a while.
    player_leads: bool,
    /// For looks alone.
    random: Random,
}

impl Default for Puffers {
    /// Those of a room without any.
    fn default() -> Puffers {
        Puffers {
            fish: Vec::new(),
            player_leads: false,
            random: Random::new(0),
        }
    }
}

impl Puffers {
    pub fn load(room: &Room, setup: Setup) -> Puffers {
        let mut puffers = Puffers {
            player_leads: setup.walks_in,
            ..Puffers::default()
        };
        let bounds = room.bounds;
        let floor = (bounds.y + bounds.height + 5) as f32;
        // The game seeds each room's random sequence with its name.
        let mut random = Random::new(room.name.encode_utf16().map(i32::from).sum());
        for entity in &room.entities {
            if entity.name != HANDLED[0] {
                for _ in 0..random_draws(entity, setup.lightning_off) {
                    random.next();
                }
                continue;
            }
            let place = vec2(
                bounds.x as f32 + entity.position.x,
                bounds.y as f32 + entity.position.y,
            );
            let faces_right = entity.attributes.bool("right").unwrap_or(false);
            let puffer = Puffer::new(entity.id, place, faces_right, floor, &mut random);
            puffers.fish.push(puffer);
        }
        puffers
    }

    /// In the order the map lists them.
    pub fn puffers(&self) -> &[Puffer] {
        &self.fish
    }

    /// Whether to draw them after the player, over whom they then lie.
    pub fn is_over_player(&self) -> bool {
        self.player_leads
    }

    /// The hitboxes of those that are there, for `Traversal::others`.
    pub fn hitboxes(&self) -> impl Iterator<Item = Rect> + '_ {
        let present = self.fish.iter().filter(|fish| fish.mood != Mood::Gone);
        present.map(|fish| {
            let area = Puffer::area_at(fish.position);
            let (left, top) = (area.left.floor() as i32, area.top.floor() as i32);
            let (right, bottom) = (area.right.ceil() as i32, area.bottom.ceil() as i32);
            Rect::new(left, top, right - left, bottom - top)
        })
    }

    /// Runs what comes before the player's update. `player` is `None` while
    /// they are dead. `springs` are the areas of those that are shown, and which
    /// way each throws.
    #[must_use]
    pub fn before_player<S: Stage>(
        &mut self,
        stage: &mut S,
        player: Option<&mut Player>,
        input: &PlayerInput,
        springs: &[(Rect, Direction)],
    ) -> Vec<Effect> {
        let is_elsewhere = player.as_ref().is_some_and(|player| {
            matches!(
                player.state(),
                State::DreamDash | State::CassetteFlight | State::Respawn
            )
        });
        self.player_leads &= !is_elsewhere;
        match self.player_leads {
            true => Vec::new(),
            false => self.run(stage, player, input, springs),
        }
    }

    /// Lets the player run into them.
    #[must_use]
    pub fn touch<S: Stage>(
        &mut self,
        stage: &mut S,
        player: &mut Player,
        input: &PlayerInput,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        let mut tick = Tick {
            input,
            random: &mut self.random,
            effects: &mut effects,
        };
        player.touch(|player| {
            for fish in &mut self.fish {
                fish.touch(stage, player, &mut tick);
            }
        });
        effects
    }

    /// Runs what comes after the player's update. The arguments are those of
    /// [`Puffers::before_player`].
    #[must_use]
    pub fn update<S: Stage>(
        &mut self,
        stage: &mut S,
        player: Option<&mut Player>,
        input: &PlayerInput,
        springs: &[(Rect, Direction)],
    ) -> Vec<Effect> {
        match self.player_leads {
            true => self.run(stage, player, input, springs),
            false => Vec::new(),
        }
    }

    fn run<S: Stage>(
        &mut self,
        stage: &mut S,
        mut player: Option<&mut Player>,
        input: &PlayerInput,
        springs: &[(Rect, Direction)],
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        let mut tick = Tick {
            input,
            random: &mut self.random,
            effects: &mut effects,
        };
        for fish in &mut self.fish {
            fish.update(stage, player.as_deref_mut(), springs, &mut tick);
        }
        effects
    }

    /// Pushes them out of the way of a platform that moved, and blows up those
    /// it crushes. Nothing carries them. The platform is at `to` already.
    #[must_use]
    pub fn platform_moved<S: Stage>(
        &mut self,
        stage: &mut S,
        mut player: Option<&mut Player>,
        input: &PlayerInput,
        id: PlatformId,
        (from, to): (Rect, Rect),
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        let platform = stage.solids().platform_mut(id);
        let Some(platform) = platform.filter(|platform| platform.collidable) else {
            return effects;
        };
        let kind = platform.kind;
        // It must not get in the way of a fish it moves.
        platform.collidable = false;
        let mut tick = Tick {
            input,
            random: &mut self.random,
            effects: &mut effects,
        };
        // The original moves along one axis and then the other.
        let corner = from.offset(to.x - from.x, 0);
        for fish in &mut self.fish {
            let area = Puffer::area_at(fish.position);
            let x = corner.x - from.x;
            if kind == PlatformKind::Solid && x != 0 && area.overlaps(corner) {
                let push = if x > 0 {
                    x - (area.left - from.right() as f32) as i32
                } else {
                    x - (area.right - from.x as f32) as i32
                };
                if fish.step_x(stage.solids(), push) {
                    fish.explode(stage, player.as_deref_mut(), &mut tick);
                }
            }
            let area = Puffer::area_at(fish.position);
            let y = to.y - corner.y;
            if y == 0 || !area.overlaps(to) {
                continue;
            }
            match kind {
                PlatformKind::Solid => {
                    let push = if y > 0 {
                        y - (area.top - corner.bottom() as f32) as i32
                    } else {
                        y - (area.bottom - corner.y as f32) as i32
                    };
                    if fish.step_y(stage.solids(), push) {
                        fish.explode(stage, player.as_deref_mut(), &mut tick);
                    }
                }
                // Only a rising one lifts what it runs into.
                PlatformKind::OneWay => {
                    if y < 0 && fish.mood != Mood::Gone && !area.overlaps(corner) {
                        fish.step_y(stage.solids(), (to.y as f32 - area.bottom) as i32);
                    }
                }
            }
        }
        if let Some(platform) = stage.solids().platform_mut(id) {
            platform.collidable = true;
        }
        effects
    }
}

/// How many random numbers the original uses up when it makes an entity.
///
/// It makes a room's entities in map order on one random sequence, and where a
/// fish starts to bob is one of those numbers. This covers every entity that
/// comes before a fish in the game's map. Those not listed use none. `floating`
/// and `movers` have lists of their own, for the rooms with what they own.
fn random_draws(entity: &Entity, lightning_off: bool) -> i32 {
    match entity.name.as_str() {
        "lightning" if lightning_off && entity.attributes.bool("perLevel") != Some(true) => 0,
        "floatySpaceBlock" if entity.attributes.bool("disableSpawnOffset") == Some(true) => 0,
        "cloud" | "fallingBlock" | "floatySpaceBlock" | "infiniteStar" | "lightning" | "refill"
        | "rotateSpinner" => 1,
        "dreamBlock" | "spinner" => 2,
        // A position for each particle.
        "seekerBarrier" => 2 * ((entity.width * entity.height + 15) / 16),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::{Inventory, Solid, SolidId};
    use crate::solids::{AIR, RoomTiles, TileMap};

    /// A room of platforms alone.
    struct Room(World);

    impl player::World for Room {
        fn bounds(&self) -> player::Rect {
            player::Rect::new(0, 0, 320, 180)
        }

        fn solid_in(&self, area: player::Rect) -> Option<SolidId> {
            self.0.solid_at(to_solids(area)).map(|_| SolidId(0))
        }

        fn solid(&self, _: SolidId) -> Option<Solid> {
            None
        }

        fn jump_throughs_in(&self, _: player::Rect) -> Vec<player::Rect> {
            Vec::new()
        }
    }

    impl Stage for Room {
        fn solids(&mut self) -> &mut World {
            &mut self.0
        }
    }

    struct Game {
        room: Room,
        puffers: Puffers,
        input: PlayerInput,
        springs: Vec<(Rect, Direction)>,
        effects: Vec<Effect>,
    }

    impl Game {
        /// One fish at (100, 100), at rest in the middle of its bobbing.
        fn new() -> Game {
            let mut fish = Puffer::new(1, vec2(100.0, 100.0), true, 185.0, &mut Random::new(7));
            fish.position = fish.anchor;
            fish.start = fish.anchor;
            fish.bobbed_to = fish.anchor;
            fish.flew_from = fish.anchor;
            fish.bob = 0.0;
            Game {
                room: Room(World::new(TileMap::default())),
                puffers: Puffers {
                    fish: vec![fish],
                    ..Puffers::default()
                },
                input: PlayerInput::default(),
                springs: Vec::new(),
                effects: Vec::new(),
            }
        }

        fn fish(&mut self) -> &mut Puffer {
            &mut self.puffers.fish[0]
        }

        fn tick(&mut self, player: Option<&mut Player>) {
            let (room, input) = (&mut self.room, &self.input);
            let effects = self
                .puffers
                .before_player(room, player, input, &self.springs);
            self.effects.extend(effects);
        }

        fn touch(&mut self, player: &mut Player) {
            let effects = self.puffers.touch(&mut self.room, player, &self.input);
            self.effects.extend(effects);
        }

        fn sounds(&mut self) -> Vec<&'static str> {
            let sound = |effect| match effect {
                Effect::Sound { event, .. } => event.rsplit('/').next(),
                _ => None,
            };
            self.effects.drain(..).filter_map(sound).collect()
        }
    }

    fn player(x: i32, y: i32) -> Player {
        let inventory = Inventory {
            dashes: 1,
            refills: true,
        };
        Player::new((x, y), inventory)
    }

    #[test]
    fn it_blows_up_beside_the_player_and_comes_back() {
        let mut game = Game::new();
        // 30 pixels away, with the middle 4.5 pixels below that of the fish.
        let mut player = player(130, 110);
        player.dashes = 0;
        game.tick(Some(&mut player));
        assert_eq!(game.sounds(), ["puffer_splode"]);
        assert_eq!(player.state(), State::Launch);
        assert_eq!((player.speed, player.dashes), (vec2(280.0, -150.0), 1));
        assert_eq!(game.puffers.hitboxes().count(), 0);

        let mut ticks = 0;
        while game.fish().mood == Mood::Gone {
            game.tick(None);
            ticks += 1;
        }
        assert!((150..=151).contains(&ticks), "{ticks}");
        // It never left, so it makes no sound of flying back.
        assert_eq!(game.sounds(), ["puffer_reform"]);
        // It leaves the player alone for half a second.
        let mut close = self::player(130, 110);
        let mut calm = 0;
        while game.fish().mood == Mood::Idle {
            game.tick(Some(&mut close));
            calm += 1;
        }
        assert!((30..=31).contains(&calm), "{calm}");
    }

    #[test]
    fn it_only_puffs_up_for_a_player_who_is_higher() {
        let mut game = Game::new();
        let mut player = player(130, 104);
        for _ in 0..60 {
            game.tick(Some(&mut player));
        }
        assert_eq!(game.sounds(), ["puffer_expand"]);
        assert_eq!(game.fish().look().image.0, "objects/puffer/alerted");
        assert!(game.fish().look().pupil.is_some());
        for _ in 0..130 {
            game.tick(None);
        }
        assert_eq!(game.sounds(), ["puffer_shrink"]);
        assert_eq!(game.fish().look().image.0, "objects/puffer/idle");
    }

    #[test]
    fn walls_stop_the_sight_and_the_blast() {
        let mut player = player(130, 110);
        let mut game = Game::new();
        game.room.0.add_solid(Rect::new(112, 80, 4, 40));
        game.tick(Some(&mut player));
        assert_eq!(game.fish().mood, Mood::Idle);

        // The same with a column of the terrain, from 112 to 120.
        let cells: Vec<char> = (0..20 * 20)
            .map(|cell| if cell % 20 == 14 { '1' } else { AIR })
            .collect();
        let tiles = RoomTiles {
            bounds: Rect::new(0, 0, 160, 160),
            columns: 20,
            cells: &cells,
        };
        let mut game = Game::new();
        game.room.0 = World::new(TileMap::new(&[tiles], &[]));
        game.tick(Some(&mut player));
        assert_eq!(game.fish().mood, Mood::Idle);

        let blast = Blast {
            at: vec2(100.0, 100.0),
            sparks: Vec::new(),
        };
        let area = Rect::new(126, 100, 8, 10);
        assert!(blast.reaches(area));
        assert!(!blast.throws(&game.room.0, area, vec2(130.0, 105.0)));
        assert!(blast.throws(&World::default(), area, vec2(130.0, 105.0)));
        assert!(!blast.reaches(Rect::new(140, 96, 8, 8)));
    }

    #[test]
    fn it_gives_way_to_a_player_from_above_and_stays_there() {
        let mut game = Game::new();
        let mut player = player(101, 96);
        player.speed.y = 160.0;
        game.touch(&mut player);
        assert_eq!(game.sounds(), ["puffer_boop"]);
        assert_eq!((player.speed.y, player.position().1), (-140.0, 95));
        // Still touching it does nothing.
        game.touch(&mut player);
        assert_eq!(game.sounds(), [""; 0]);
        while game.fish().mood == Mood::Hit {
            game.tick(None);
        }
        let rest = game.fish().position;
        // 200 pixels a second, slowed by 320, takes it about 62 pixels down.
        assert!((160.0..165.0).contains(&rest.y), "{rest:?}");
        for _ in 0..240 {
            game.tick(None);
            let away = game.fish().position - rest;
            assert!(away.x.abs() <= 3.0 && away.y.abs() <= 2.0, "{away:?}");
        }
    }

    #[test]
    fn a_player_who_runs_into_its_side_sets_it_off() {
        let mut game = Game::new();
        let mut player = player(92, 106);
        game.touch(&mut player);
        assert_eq!(game.sounds(), ["puffer_splode"]);
        // It throws them sideways, though they are hardly beside it.
        assert_eq!(player.speed, vec2(-280.0, -150.0));
    }

    #[test]
    fn it_throws_a_player_who_is_almost_below_it_to_the_side() {
        let mut game = Game::new();
        let mut player = player(110, 125);
        game.tick(Some(&mut player));
        assert_eq!(player.speed, vec2(280.0, -150.0));
    }

    #[test]
    fn springs_throw_it_unless_it_flies_their_way() {
        for (direction, rect, speed) in [
            (Direction::Up, Rect::new(92, 106, 16, 6), vec2(0.0, -224.0)),
            (Direction::Right, Rect::new(90, 92, 6, 16), vec2(280.0, 0.0)),
            (
                Direction::Left,
                Rect::new(104, 92, 6, 16),
                vec2(-280.0, 0.0),
            ),
        ] {
            let mut game = Game::new();
            game.springs = vec![(Rect::new(0, 0, 16, 6), Direction::Up), (rect, direction)];
            game.tick(None);
            assert_eq!(game.fish().speed, speed);
            assert_eq!(game.effects[1], Effect::SpringBounced { index: 1 });
            assert_eq!(game.sounds(), ["spring"]);
            game.tick(None);
            assert_eq!(game.sounds(), [""; 0], "{direction:?}");
        }
    }

    #[test]
    fn it_falls_out_of_the_room_without_a_blast_and_flies_back() {
        let mut game = Game::new();
        game.fish().floor = 120.0;
        game.touch(&mut player(100, 96));
        for _ in 0..240 {
            game.tick(None);
        }
        assert_eq!(
            game.sounds(),
            ["puffer_boop", "puffer_return", "puffer_reform"]
        );
        assert!((game.fish().position.y - 100.0).abs() <= 2.0);
    }

    #[test]
    fn a_solid_pushes_it_and_crushes_it_against_another() {
        let mut game = Game::new();
        let from = Rect::new(80, 90, 10, 20);
        let pusher = game.room.0.add_solid(from);
        let push = |game: &mut Game, from: Rect, to: Rect| {
            game.room.0.platform_mut(pusher).unwrap().rect = to;
            let (room, input) = (&mut game.room, &game.input);
            let moved = game
                .puffers
                .platform_moved(room, None, input, pusher, (from, to));
            game.effects.extend(moved);
        };
        let to = from.offset(8, 0);
        push(&mut game, from, to);
        assert_eq!(game.fish().position, vec2(104.0, 100.0));
        assert_eq!(game.sounds(), [""; 0]);
        game.room.0.add_solid(Rect::new(112, 90, 10, 20));
        push(&mut game, to, to.offset(8, 0));
        assert_eq!(game.sounds(), ["puffer_splode"]);
        assert!(game.room.0.platform(pusher).unwrap().collidable);
    }

    #[test]
    fn whoever_walks_in_moves_before_the_fish() {
        for walks_in in [false, true] {
            let mut game = Game::new();
            game.puffers.player_leads = walks_in;
            let mut player = player(130, 110);
            game.tick(Some(&mut player));
            assert_eq!(player.state() == State::Launch, !walks_in);
            let (room, input) = (&mut game.room, &game.input);
            let late = game.puffers.update(room, Some(&mut player), input, &[]);
            assert_eq!(late.is_empty(), !walks_in);
            assert_eq!(player.state(), State::Launch);
        }
    }
}
