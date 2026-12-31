//! Farewell's birds that catch the player and throw them on (`flingBird`). The
//! two birds that carry the player off in a scene (`flingBirdIntro`) are in
//! `farewell.rs`.
//!
//! A room lists each place where its bird stops as an entity of its own, with
//! the way to the next as nodes. [`FlingBirds::load`] makes one bird of them.
//! Each tick, unless the game is frozen or a transition runs:
//!
//! 1. scale the length of the tick by [`FlingBirds::time_rate`], as it was when
//!    the tick began;
//! 2. call [`Player::update`], and move the camera;
//! 3. call [`FlingBirds::touch`], unless the player is dead or in
//!    [`State::CassetteFlight`](crate::player::State::CassetteFlight);
//! 4. call [`FlingBirds::update`], also while the player is dead or gone.
//!
//! While a transition runs, call [`FlingBirds::fade`] on the room that is left.
//! These change the player directly, as the original's bird does. What is left
//! for the caller comes back as [`Effect`]s.

use std::f32::consts::PI;

use crate::motion::Tour;
use crate::maps::{Entity, Point, Room};
use crate::player::{Player, Rect, State as PlayerState, Vec2, World, vec2};

/// Every map entity name that [`FlingBirds::load`] understands.
pub const HANDLED: [&str; 1] = ["flingBird"];

/// Between the player, at 0, and what lies in front of them.
pub const DEPTH: i32 = -1;
/// The trail lies as deep as the player.
pub const TRAIL_DEPTH: i32 = 0;
/// Where the bird's place is in its images, which are 32 by 32.
pub const ORIGIN: (f32, f32) = (16.0, 24.0);
pub const TRAIL_COLOR: [u8; 3] = [0x63, 0x9b, 0xff];

/// The speed at which the bird lets go of the player.
const THROW_SPEED: Vec2 = vec2(380.0, -100.0);
const RADIUS: f32 = 16.0;
/// A player this far to the right has flown past.
const SKIP_DISTANCE: f32 = 100.0;
const SPRITE_OFFSET: Vec2 = vec2(0.0, 8.0);
/// In pixels a second, along a curve.
const FLY_SPEED: f32 = 500.0;
const TRAIL_GAP: f32 = 32.0;
const SLOW_TIME_RATE: f32 = 0.8;
const SCREEN: Vec2 = vec2(320.0, 180.0);

/// Something for the caller to do. All positions are in world pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Effect {
    Sound {
        event: &'static str,
        position: Vec2,
    },
    /// Start [`FLIGHT_SOUND`], which follows the bird. Let one that still plays
    /// fade out.
    StartFlightSound {
        position: Vec2,
    },
    MoveFlightSound {
        position: Vec2,
    },
    /// The bird has gone. Let its sound fade out. Do so too when its room goes.
    StopFlightSound,
    /// Pause the game for this many seconds, or for longer if it already is.
    Freeze(f32),
    /// Shake the screen every way.
    Shake {
        seconds: f32,
    },
    Rumble(Rumble),
}

pub const FLIGHT_SOUND: &str = "event:/new_content/game/10_farewell/bird_relocate";

/// Both are of medium length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rumble {
    Light,
    Strong,
}

/// What the bird needs to know of the room.
#[derive(Clone, Copy, Debug)]
pub struct Surroundings {
    /// Seconds in this tick, after every change of speed.
    pub delta: f32,
    /// The camera's top left corner, not rounded.
    pub camera: Vec2,
    /// Whether any `lightning` is left in the room, without what went in the
    /// tick before.
    pub has_lightning: bool,
}

/// How far the level is zoomed in. The view that `target` would show, about
/// `focus` on the 320x180 screen, stays in place meanwhile.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zoom {
    pub factor: f32,
    pub target: f32,
    pub focus: Vec2,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Picture {
    /// An image of the gameplay atlas and its frame.
    pub image: (&'static str, usize),
    /// Where its [`ORIGIN`] goes. Do not round it.
    pub position: Vec2,
    /// Negative to mirror it.
    pub scale: (f32, f32),
    /// Clockwise, in radians, after scaling.
    pub rotation: f32,
    pub alpha: f32,
}

/// What the bird leaves behind: its shape filled with [`TRAIL_COLOR`]. The
/// original keeps these through a transition, so give them to the next room.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trail {
    shape: Picture,
    age: f32,
}

impl Trail {
    /// `None` in the tick that leaves it, when it is not drawn yet.
    pub fn picture(&self) -> Option<Picture> {
        let rest = 1.0 - self.age;
        (self.age > 0.0).then_some(Picture {
            alpha: (0.75 * rest * rest * rest).max(0.0),
            ..self.shape
        })
    }

    /// How much of its second has passed.
    pub fn age(&self) -> f32 {
        self.age
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Hovers until the player touches it or has gone past.
    Waits,
    /// Holds and throws the player.
    Flings,
    /// On the way to the next place to stop.
    Flies,
    /// At the end of its way, until the last lightning has gone.
    WaitsForClear,
    Leaves,
}

// Arithmetic. The original works out a whole expression in 64 bits and rounds
// what it stores or passes on to 32. That decides on which tick things happen.

fn wide(value: f32) -> f64 {
    f64::from(value)
}

fn dot(a: Vec2, b: Vec2) -> f32 {
    (wide(a.x) * wide(b.x) + wide(a.y) * wide(b.y)) as f32
}

/// Scales a vector to length 1. One of no length stays.
fn unit(vector: Vec2) -> Vec2 {
    if vector == Vec2::ZERO {
        return vector;
    }
    vector * (1.0 / vector.length())
}

fn approach(from: Vec2, to: Vec2, step: f32) -> Vec2 {
    let difference = to - from;
    if from == to || step == 0.0 {
        from
    } else if difference.length() < step {
        to
    } else {
        from + unit(difference) * step
    }
}

fn angle(from: Vec2, to: Vec2) -> f32 {
    let difference = to - from;
    wide(difference.y).atan2(wide(difference.x)) as f32
}

fn sine_in_out(t: f32) -> f32 {
    let cosine = wide((PI * t) as f32).cos() as f32;
    (-wide(cosine) / 2.0 + 0.5) as f32
}

/// A curve from one point to another, bent towards a third.
#[derive(Clone, Copy, Debug)]
struct Curve {
    from: Vec2,
    bend: Vec2,
    to: Vec2,
}

impl Curve {
    /// Here the original rounds each step, which shows in how the bird turns.
    fn at(&self, t: f32) -> Vec2 {
        let rest = 1.0 - t;
        self.from * (rest * rest) + self.bend * (2.0 * rest * t) + self.to * (t * t)
    }

    fn length(&self) -> f32 {
        let mut last = self.from;
        let mut length = 0.0;
        for step in 1..=32 {
            let at = self.at(step as f32 / 32.0);
            length += (at - last).length();
            last = at;
        }
        length
    }
}

// The bird's sprite

#[derive(Debug, PartialEq)]
struct Clip {
    path: &'static str,
    delay: f32,
    frames: &'static [usize],
    /// What follows. `None` starts over.
    next: Option<&'static Clip>,
    /// Whether it flaps its wings on its first frame.
    flaps: bool,
}

static HOVER: Clip = Clip {
    path: "characters/bird/hover",
    delay: 0.1,
    frames: &[0, 1, 2, 3, 4, 5],
    next: None,
    flaps: true,
};
static HOVER_STRESSED: Clip = Clip {
    path: "characters/bird/hoverStressed",
    delay: 0.07,
    ..HOVER
};
static FLY: Clip = Clip {
    path: "characters/bird/fly",
    delay: 0.1,
    frames: &[3, 0, 1, 2],
    next: None,
    flaps: true,
};
static THROW: Clip = Clip {
    path: "characters/bird/throw",
    delay: 0.08,
    frames: &[0, 1, 2, 3, 4, 5, 6],
    next: Some(&HOVER),
    flaps: false,
};

#[derive(Clone, Copy, Debug)]
struct Sprite {
    clip: &'static Clip,
    frame: usize,
    timer: f32,
    /// From the bird's place.
    offset: Vec2,
    scale: (f32, f32),
    rotation: f32,
    alpha: f32,
    /// How often it has come to a frame with a flap in this tick.
    flaps: u32,
}

impl Sprite {
    /// Goes on if the clip already plays.
    fn play(&mut self, clip: &'static Clip) {
        if self.clip != clip {
            self.clip = clip;
            self.timer = 0.0;
            self.show(0);
        }
    }

    fn show(&mut self, frame: usize) {
        self.frame = frame;
        self.flaps += u32::from(self.clip.flaps && frame == 0);
    }

    fn update(&mut self, delta: f32) {
        self.timer += delta;
        if self.timer < self.clip.delay {
            return;
        }
        self.timer -= self.clip.delay;
        if self.frame + 1 < self.clip.frames.len() {
            self.show(self.frame + 1);
        } else {
            self.clip = self.clip.next.unwrap_or(self.clip);
            self.show(0);
        }
    }
}

// What the bird is doing. Each step takes at least one tick, as each `yield` in
// the original's coroutines does.

#[derive(Clone, Copy, Debug)]
enum Step {
    /// Slows down with the player.
    Catch,
    /// Swings back, until the wait is over.
    SwingBack(f32),
    SwingForward(f32),
    /// Has let go of the player.
    Recover(f32),
    TakeOff,
    TurnAway,
    Fly(Flight),
    /// What it does once a flight is over, one tick after its end.
    Arrive(Destination),
}

#[derive(Clone, Copy, Debug)]
struct Flight {
    curve: Curve,
    seconds: f32,
    /// How far along the curve it is, from 0 to 1.
    progress: f32,
    /// Where it last left a trail.
    trail_at: Vec2,
    is_new: bool,
    leads_to: Destination,
}

#[derive(Clone, Copy, Debug)]
enum Destination {
    /// Amid the way to the next stop. The number is that of the next node.
    Node(usize),
    Stop,
    /// Out of the room.
    Away,
}

#[derive(Clone, Copy, Debug)]
struct ZoomMove {
    /// Known once it starts.
    from: Option<f32>,
    /// `None` leads back to the whole view.
    to: Option<(f32, Vec2)>,
    seconds: f32,
    progress: f32,
}

impl ZoomMove {
    fn new(to: Option<(f32, Vec2)>, seconds: f32) -> ZoomMove {
        ZoomMove {
            from: None,
            to,
            seconds,
            progress: 0.0,
        }
    }

    /// Returns false once it is over.
    fn update(&mut self, zoom: &mut Option<Zoom>, delta: f32) -> bool {
        let factor = zoom.map_or(1.0, |zoom| zoom.factor);
        let from = match self.from {
            Some(from) => {
                self.progress = (wide(self.progress) + wide(delta) / wide(self.seconds)) as f32;
                from
            }
            None => *self.from.insert(factor),
        };
        if let Some((target, focus)) = self.to {
            *zoom = Some(Zoom {
                factor,
                target,
                focus,
            });
        }
        let runs = self.progress < 1.0;
        if !runs && self.to.is_none() {
            *zoom = None;
        }
        if let Some(zoom) = zoom {
            let to = self.to.map_or(1.0, |(target, _)| target);
            let eased = sine_in_out(self.progress.clamp(0.0, 1.0));
            zoom.factor = if runs {
                (wide(from) + (wide(to) - wide(from)) * wide(eased)) as f32
            } else {
                to
            };
        }
        runs
    }
}

/// A place where the bird stops.
#[derive(Clone, Debug)]
struct Stop {
    /// The map entity.
    id: i32,
    /// Its own place, then by turns the bends and ends of the curves that lead
    /// on. One bend is left for the curve to the next stop.
    nodes: Vec<Vec2>,
    /// Whether the bird moves on from here as soon as the lightning breaks.
    waits_for_clear: bool,
}

/// The one bird of a room, wherever it is on its way.
#[derive(Clone, Debug)]
pub struct Bird {
    /// The map entity where it started.
    pub id: i32,
    pub position: Vec2,
    state: State,
    sprite: Sprite,
    speed: Vec2,
    target_speed: Vec2,
    acceleration: f32,
    step: Option<Step>,
    zoom_move: Option<ZoomMove>,
    stops: Vec<Stop>,
    stop: usize,
    has_flight_sound: bool,
    is_gone: bool,
}

impl Bird {
    pub fn state(&self) -> State {
        self.state
    }

    /// Which of its stops it is at, or on the way to. One past the last at the
    /// end of its way.
    pub fn stop(&self) -> usize {
        self.stop
    }

    pub fn stops(&self) -> usize {
        self.stops.len()
    }

    pub fn speed(&self) -> Vec2 {
        self.speed
    }

    pub fn picture(&self) -> Picture {
        let sprite = &self.sprite;
        Picture {
            image: (sprite.clip.path, sprite.clip.frames[sprite.frame]),
            position: self.position + sprite.offset,
            scale: sprite.scale,
            rotation: sprite.rotation,
            alpha: sprite.alpha,
        }
    }

    fn touches(&self, area: Rect) -> bool {
        let (left, top) = (area.x as f32, area.y as f32);
        let nearest = vec2(
            self.position.x.clamp(left, left + area.width as f32),
            self.position.y.clamp(top, top + area.height as f32),
        );
        let away = self.position - nearest;
        dot(away, away) < RADIUS * RADIUS
    }

    fn fly_to(&self, bend: Vec2, to: Vec2, leads_to: Destination) -> Step {
        let from = self.position;
        let curve = Curve { from, bend, to };
        Step::Fly(Flight {
            curve,
            seconds: curve.length() / FLY_SPEED,
            progress: 0.016,
            trail_at: from,
            is_new: true,
            leads_to,
        })
    }

    /// Goes on from the node before this one.
    fn follow_nodes(&mut self, node: usize) -> Option<Step> {
        let nodes = &self.stops[self.stop].nodes;
        if node + 1 < nodes.len() {
            return Some(self.fly_to(nodes[node], nodes[node + 1], Destination::Node(node + 2)));
        }
        let bend = nodes[nodes.len() - 1];
        self.stop += 1;
        match self.stops.get(self.stop) {
            Some(next) => Some(self.fly_to(bend, next.nodes[0], Destination::Stop)),
            None => self.settle(),
        }
    }

    fn settle(&mut self) -> Option<Step> {
        self.sprite.rotation = 0.0;
        let (state, side, clip) = match self.stops.get(self.stop) {
            None => (State::WaitsForClear, 1.0, &HOVER_STRESSED),
            Some(stop) if stop.waits_for_clear => (State::Waits, -1.0, &HOVER_STRESSED),
            Some(_) => (State::Waits, -1.0, &HOVER),
        };
        self.sprite.scale = (side, 1.0);
        self.sprite.play(clip);
        self.state = state;
        None
    }

    fn fly(&mut self, flight: &mut Flight, delta: f32, trails: &mut Vec<Trail>) -> Step {
        if !flight.is_new {
            let step = wide(delta) / wide(flight.seconds);
            flight.progress = (wide(flight.progress) + step) as f32;
        }
        flight.is_new = false;
        let t = flight.progress;
        if t > 1.0 {
            self.position = flight.curve.to;
            return Step::Arrive(flight.leads_to);
        }
        let at = flight.curve.at(t);
        self.position = vec2(at.x.floor(), at.y.floor());
        let behind = flight.curve.at((t - 0.05).max(0.0));
        let ahead = flight.curve.at((t + 0.05).min(1.0));
        self.sprite.rotation = angle(behind, ahead);
        self.sprite.scale = (1.25, 0.7);
        if (flight.trail_at - self.position).length() > TRAIL_GAP {
            trails.push(Trail {
                shape: self.picture(),
                age: 0.0,
            });
            flight.trail_at = self.position;
        }
        Step::Fly(*flight)
    }
}

/// A room's fling bird, if it has one, and what it left in the air.
#[derive(Clone, Debug, Default)]
pub struct FlingBirds {
    bird: Option<Bird>,
    /// Those of the room before may be put here too.
    pub trails: Vec<Trail>,
    zoom: Option<Zoom>,
    slows_time: bool,
    /// The right edge of the room.
    right: f32,
    /// The original takes the dead player away one tick later.
    was_dead: bool,
    /// See [`FlingBirds::lightning_broke`].
    lightning_broke: bool,
}

impl FlingBirds {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        tour.all("fling bird", self.bird.iter_mut().map(|bird| &mut bird.position));
    }

    /// Makes the room's bird. `player_x` is where the player is at that moment:
    /// at their spawn, or on the edge that they walk in through. If that is to
    /// the right of the first stop, no bird comes at all, wherever its other
    /// stops are.
    pub fn load(room: &Room, player_x: f32) -> FlingBirds {
        let corner = vec2(room.bounds.x as f32, room.bounds.y as f32);
        let place = |at: Point| vec2(at.x, at.y) + corner;
        let is_bird = |entity: &&Entity| HANDLED.contains(&entity.name.as_str());
        let stops = room.entities.iter().filter(is_bird).map(|entity| Stop {
            id: entity.id,
            nodes: std::iter::once(entity.position)
                .chain(entity.nodes.iter().copied())
                .map(place)
                .collect(),
            waits_for_clear: entity.attributes.bool("waiting").unwrap_or(false),
        });
        let right = (room.bounds.x + room.bounds.width) as f32;
        FlingBirds::new(stops.collect(), right, player_x)
    }

    fn new(mut stops: Vec<Stop>, right: f32, player_x: f32) -> FlingBirds {
        stops.sort_by(|a, b| a.nodes[0].x.total_cmp(&b.nodes[0].x));
        let first = stops.first().filter(|stop| player_x <= stop.nodes[0].x);
        let bird = first.cloned().map(|first| {
            let (clip, side) = if first.waits_for_clear {
                (&HOVER_STRESSED, 1.0)
            } else {
                (&HOVER, -1.0)
            };
            Bird {
                id: first.id,
                position: first.nodes[0],
                state: State::Waits,
                sprite: Sprite {
                    clip,
                    frame: 0,
                    timer: 0.0,
                    offset: SPRITE_OFFSET,
                    scale: (side, 1.0),
                    rotation: 0.0,
                    alpha: 1.0,
                    flaps: 0,
                },
                speed: Vec2::ZERO,
                target_speed: Vec2::ZERO,
                acceleration: 0.0,
                step: None,
                zoom_move: None,
                stops,
                stop: 0,
                has_flight_sound: false,
                is_gone: false,
            }
        });
        FlingBirds {
            bird,
            right,
            ..FlingBirds::default()
        }
    }

    pub fn bird(&self) -> Option<&Bird> {
        self.bird.as_ref()
    }

    /// How fast time passes for everything in the level. If the player dies in
    /// its claws, it is slow until the bird would have let go or the room is
    /// loaded again.
    pub fn time_rate(&self) -> f32 {
        if self.slows_time { SLOW_TIME_RATE } else { 1.0 }
    }

    /// `None` while the level is not zoomed in.
    pub fn zoom(&self) -> Option<Zoom> {
        self.zoom
    }

    /// Tells the bird that a breaker box has removed the room's lightning. Call
    /// this after the [`FlingBirds::update`] of the tick in which that happens,
    /// as the original's box moves after the bird. The session flag
    /// `disable_lightning` is no reason to call it.
    pub fn lightning_broke(&mut self) {
        self.lightning_broke = true;
    }

    /// Fades the bird of a room that the player leaves. `progress` is how far
    /// the camera's move is, from 0 to 1.
    pub fn fade(&mut self, progress: f32) {
        if let Some(bird) = &mut self.bird {
            let gone = (wide(progress) / wide(0.4_f32)) as f32;
            bird.sprite.alpha = (1.0 - gone).max(0.0);
        }
    }

    /// Lets the bird catch a player who touches it.
    #[must_use]
    pub fn touch<W: World>(&mut self, world: &mut W, player: &mut Player) -> Option<Effect> {
        let bird = self.bird.as_mut()?;
        if bird.state != State::Waits || !bird.touches(player.hurtbox()) {
            return None;
        }
        if !player.touch(|player| player.start_bird_fling(world, bird.position)) {
            return None;
        }
        bird.speed = vec2(player.speed.x * 0.4, 120.0);
        bird.target_speed = Vec2::ZERO;
        bird.acceleration = 1000.0;
        player.speed = Vec2::ZERO;
        bird.state = State::Flings;
        bird.step = Some(Step::Catch);
        Some(Effect::Sound {
            event: "event:/new_content/game/10_farewell/bird_throw",
            position: bird.position,
        })
    }

    /// Moves the bird, and the player along with it. `player` is `None` once
    /// their body has burst or they have not appeared yet.
    #[must_use]
    pub fn update<W: World>(
        &mut self,
        world: &mut W,
        mut player: Option<&mut Player>,
        around: &Surroundings,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        self.trails.retain(|trail| trail.age < 1.0);
        for trail in &mut self.trails {
            trail.age += around.delta;
        }
        let is_dead = matches!(&player, Some(it) if it.state() == PlayerState::Dead);
        if std::mem::replace(&mut self.was_dead, is_dead) && is_dead {
            player = None;
        }
        if self.bird.as_ref().is_some_and(|bird| bird.is_gone) {
            self.bird = None;
            effects.push(Effect::StopFlightSound);
        }
        let Some(mut bird) = self.bird.take() else {
            return effects;
        };

        let delta = around.delta;
        bird.sprite.flaps = 0;
        bird.sprite.update(delta);
        self.flap(&mut bird, around, &mut effects);
        if bird.has_flight_sound {
            effects.push(Effect::MoveFlightSound {
                position: bird.position,
            });
        }
        // Before the steps, as what they start here moves from the next tick.
        if let Some(zoom_move) = &mut bird.zoom_move
            && !zoom_move.update(&mut self.zoom, delta)
        {
            bird.zoom_move = None;
        }
        if let Some(step) = bird.step.take() {
            let player = player.as_deref_mut();
            bird.step = self.advance(&mut bird, step, world, player, around, &mut effects);
        }
        self.flap(&mut bird, around, &mut effects);

        if bird.state != State::Waits {
            bird.sprite.offset = approach(bird.sprite.offset, SPRITE_OFFSET, 32.0 * delta);
        }
        match bird.state {
            State::Waits => self.wait(&mut bird, player.as_deref(), delta),
            State::Flings => {
                let step = bird.acceleration * delta;
                bird.speed = approach(bird.speed, bird.target_speed, step);
                bird.position += bird.speed * delta;
            }
            State::WaitsForClear if !around.has_lightning || bird.position.x > self.right => {
                bird.sprite.scale.0 = 1.0;
                bird.state = State::Leaves;
                bird.step = Some(Step::TurnAway);
            }
            State::Flies | State::WaitsForClear | State::Leaves => {}
        }
        if let Some(player) = player {
            player.follow_bird(bird.position);
        }
        self.bird = Some(bird);
        effects
    }

    /// The flaps are heard where the bird was when it came to the frame.
    fn flap(&self, bird: &mut Bird, around: &Surroundings, effects: &mut Vec<Effect>) {
        let position = bird.position + bird.sprite.offset;
        let from = around.camera - vec2(32.0, 32.0);
        let to = around.camera + SCREEN + vec2(32.0, 32.0);
        let is_near = position.x >= from.x
            && position.y >= from.y
            && position.x <= to.x
            && position.y <= to.y;
        for _ in 0..std::mem::take(&mut bird.sprite.flaps) {
            if is_near {
                effects.push(Effect::Sound {
                    event: "event:/new_content/game/10_farewell/bird_wingflap",
                    position,
                });
            }
        }
    }

    /// Leans towards the player, or moves on without them.
    fn wait(&self, bird: &mut Bird, player: Option<&Player>, delta: f32) {
        let has_passed =
            player.is_some_and(|player| player.place().x - bird.position.x >= SKIP_DISTANCE);
        if has_passed || (bird.stops[bird.stop].waits_for_clear && self.lightning_broke) {
            bird.state = State::Flies;
            bird.step = Some(Step::TakeOff);
        } else if let Some(player) = player {
            let away = player.center() - bird.position;
            let nearness = ((wide(away.length()) - 16.0) / 48.0) as f32;
            let lean = (wide(nearness.clamp(0.0, 1.0)) * -12.0 + 12.0) as f32;
            let to = SPRITE_OFFSET + unit(away) * lean;
            bird.sprite.offset = approach(bird.sprite.offset, to, 32.0 * delta);
        }
    }

    fn advance<W: World>(
        &mut self,
        bird: &mut Bird,
        step: Step,
        world: &mut W,
        player: Option<&mut Player>,
        around: &Surroundings,
        effects: &mut Vec<Effect>,
    ) -> Option<Step> {
        let delta = around.delta;
        match step {
            Step::Catch => {
                if !self.slows_time {
                    if let Some(player) = player {
                        let at = player.place() - around.camera;
                        let focus = vec2(at.x.clamp(145.0, 215.0), at.y.clamp(85.0, 95.0));
                        bird.zoom_move = Some(ZoomMove::new(Some((1.1, focus)), 0.2));
                    }
                    self.slows_time = true;
                    effects.push(Effect::Rumble(Rumble::Light));
                }
                if bird.speed != Vec2::ZERO {
                    return Some(Step::Catch);
                }
                bird.sprite.play(&THROW);
                bird.sprite.scale.0 = 1.0;
                bird.speed = vec2(-140.0, 140.0);
                bird.target_speed = Vec2::ZERO;
                bird.acceleration = 1400.0;
                Some(Step::SwingBack(0.1))
            }
            Step::SwingBack(wait) if wait > 0.0 => Some(Step::SwingBack(wait - delta)),
            Step::SwingBack(_) => {
                effects.push(Effect::Freeze(0.05));
                bird.target_speed = THROW_SPEED;
                bird.acceleration = 6000.0;
                Some(Step::SwingForward(0.1))
            }
            Step::SwingForward(wait) if wait > 0.0 => Some(Step::SwingForward(wait - delta)),
            Step::SwingForward(_) => {
                effects.push(Effect::Rumble(Rumble::Strong));
                self.slows_time = false;
                effects.push(Effect::Shake { seconds: 0.3 });
                bird.zoom_move = Some(ZoomMove::new(None, 0.1));
                if let Some(player) = player {
                    player.finish_bird_fling(world, THROW_SPEED);
                }
                bird.target_speed = Vec2::ZERO;
                bird.acceleration = 4000.0;
                Some(Step::Recover(0.3))
            }
            Step::Recover(wait) if wait > 0.0 => Some(Step::Recover(wait - delta)),
            Step::Recover(_) => Some(Step::TakeOff),
            Step::TakeOff => {
                bird.state = State::Flies;
                bird.sprite.play(&FLY);
                bird.sprite.scale.0 = 1.0;
                bird.has_flight_sound = true;
                effects.push(Effect::StartFlightSound {
                    position: bird.position,
                });
                bird.follow_nodes(1)
            }
            Step::TurnAway => {
                bird.sprite.scale.0 = 1.0;
                bird.sprite.play(&FLY);
                let to = vec2(self.right + 32.0, bird.position.y);
                let bend = (bird.position + to) * 0.5 - vec2(0.0, 12.0);
                Some(bird.fly_to(bend, to, Destination::Away))
            }
            Step::Fly(mut flight) => Some(bird.fly(&mut flight, delta, &mut self.trails)),
            Step::Arrive(Destination::Node(next)) => bird.follow_nodes(next),
            Step::Arrive(Destination::Stop) => bird.settle(),
            Step::Arrive(Destination::Away) => {
                bird.is_gone = true;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::{DELTA, Inventory, PlayerInput, Solid, SolidId};

    struct Air;
    impl World for Air {
        fn bounds(&self) -> Rect {
            Rect::new(0, 0, 2000, 200)
        }
        fn solid_in(&self, _: Rect) -> Option<SolidId> {
            None
        }
        fn solid(&self, _: SolidId) -> Option<Solid> {
            None
        }
        fn jump_throughs_in(&self, _: Rect) -> Vec<Rect> {
            Vec::new()
        }
    }

    fn stop(id: i32, x: f32, waits_for_clear: bool) -> Stop {
        Stop {
            id,
            nodes: vec![vec2(x, 100.0), vec2(x + 100.0, 60.0)],
            waits_for_clear,
        }
    }

    fn player(x: i32) -> Player {
        Player::new((x, 114), Inventory::default())
    }

    /// Whole ticks, without regard to freezes.
    fn run(birds: &mut FlingBirds, player: &mut Player, ticks: usize) -> Vec<Effect> {
        let mut effects = Vec::new();
        for _ in 0..ticks {
            let delta = DELTA * birds.time_rate();
            player.set_step(delta);
            player.update(&mut Air, &mut PlayerInput::default());
            effects.extend(birds.touch(&mut Air, player));
            let around = Surroundings {
                delta,
                camera: Vec2::ZERO,
                has_lightning: true,
            };
            effects.extend(birds.update(&mut Air, Some(player), &around));
        }
        effects
    }

    #[test]
    fn one_bird_goes_from_the_leftmost_stop() {
        let stops = || vec![stop(3, 900.0, false), stop(1, 300.0, false)];
        let birds = FlingBirds::new(stops(), 2000.0, 300.0);
        let bird = birds.bird().unwrap();
        assert_eq!((bird.id, bird.position.x, bird.stops()), (1, 300.0, 2));
        // A player who starts further right finds none, not even the second.
        assert!(FlingBirds::new(stops(), 2000.0, 301.0).bird().is_none());
    }

    #[test]
    fn it_catches_and_throws_the_player_and_flies_on() {
        let mut birds = FlingBirds::new(
            vec![stop(1, 300.0, false), stop(2, 700.0, false)],
            2000.0,
            0.0,
        );
        let mut player = player(300);
        player.dashes = 0;
        run(&mut birds, &mut player, 1);
        assert_eq!((player.state(), player.dashes), (PlayerState::BirdFling, 1));
        assert_eq!(birds.time_rate(), SLOW_TIME_RATE);
        let effects = run(&mut birds, &mut player, 27);
        assert!(
            effects.contains(&Effect::Freeze(0.05))
                && effects.contains(&Effect::Shake { seconds: 0.3 })
        );
        assert_eq!(
            (player.state(), player.speed),
            (PlayerState::Normal, THROW_SPEED)
        );
        assert_eq!(birds.time_rate(), 1.0);
        run(&mut birds, &mut player, 120);
        let bird = birds.bird().unwrap();
        assert_eq!(
            (bird.state(), bird.stop(), bird.position),
            (State::Waits, 1, vec2(700.0, 100.0))
        );
    }

    #[test]
    fn it_moves_on_once_passed_or_when_the_lightning_breaks() {
        let stops = |waits| vec![stop(1, 300.0, waits), stop(2, 700.0, false)];
        let step = |birds: &mut FlingBirds, x| {
            let around = Surroundings {
                delta: DELTA,
                camera: Vec2::ZERO,
                has_lightning: true,
            };
            let _ = birds.update(&mut Air, Some(&mut player(x)), &around);
            birds.bird().unwrap().state()
        };
        let mut birds = FlingBirds::new(stops(false), 2000.0, 0.0);
        birds.lightning_broke();
        assert_eq!(step(&mut birds, 399), State::Waits);
        assert_eq!(step(&mut birds, 400), State::Flies);
        let mut birds = FlingBirds::new(stops(true), 2000.0, 0.0);
        assert_eq!(step(&mut birds, 200), State::Waits);
        birds.lightning_broke();
        assert_eq!(step(&mut birds, 200), State::Flies);
    }
}
