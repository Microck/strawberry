//! Farewell's lightning (`lightning`), which kills on touch, and the breaker
//! boxes (`lightningBlock`) that turn it off after two dashes.
//!
//! One [`Lightning`] lasts for the whole level, as its glow goes on from room to
//! room. The boxes are solids in the shared [`World`], so call
//! [`Lightning::enter`] with the room's other platforms, before
//! `Entities::load`, which fixes spikes to the boxes.
//!
//! Each tick, unless the game is frozen or paused:
//!
//! 1. call [`Lightning::before_player`];
//! 2. update the player, whose `World::dashed_into` must ask
//!    [`Lightning::dashed_into`];
//! 3. call [`Lightning::touch`], unless the player is dead or in
//!    [`State::CassetteFlight`], and kill the player if it says so;
//! 4. call [`Lightning::update`] and carry out its [`Effect`]s.
//!
//! While a transition runs, call [`Lightning::update_transition`] alone, and
//! [`Lightning::finish_transition`] as it ends.
//!
//! The hum of the lightning and the music of a box are in `music`. The bloom
//! around the lightning is not drawn, as the renderer has none.

use std::collections::HashSet;
use std::f32::consts::{PI, TAU};

use crate::maps::{self, Entity, Room, TILE_SIZE};
use crate::movers::{FAREWELL, Making, pass_over};
use crate::player::{
    DELTA, DashCollision, Player, PlayerInput, Rect as PlayerRect, Solid, SolidId, State, Vec2,
    World as PlayerWorld, vec2,
};
use crate::runtime::{self, Frame, HEIGHT, WIDTH};
use crate::solids::{Axis, Platform, PlatformId, Rect, World};
use crate::runtime::{Random, calc};

/// Every map entity name that [`Lightning::enter`] understands.
pub const HANDLED: [&str; 2] = ["lightning", "lightningBlock"];

/// The session flag that keeps lightning off, apart from that with `perLevel`.
pub const FLAG: &str = "disable_lightning";

/// Something for the caller to do. All positions are in world pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Sound {
        event: &'static str,
        position: Vec2,
    },
    /// The sound of a box's first hit. `None` lets it fade out, which a second
    /// hit does. Stop it when the room goes, too.
    HitSound {
        entity_id: i32,
        event: Option<&'static str>,
        position: Vec2,
    },
    /// Stop the game for this long, in seconds.
    Freeze(f32),
    /// Shake the screen for 0.3 seconds, to and fro along `direction` or, if
    /// that is zero, all over.
    Shake {
        direction: Vec2,
    },
    /// Call `Triggers::quake_at`, and break the walls that a quake breaks.
    Quake {
        x: f32,
    },
    /// Set this session flag.
    SetFlag(&'static str),
    /// Call `music::LevelMusic::break_lightning_box` with this entity.
    BoxBroke {
        entity_id: i32,
    },
    /// Do away with the spikes on this platform.
    FixturesGone(PlatformId),
    /// A box has moved. The player and its spikes know; carry loose things.
    BoxMoved {
        platform: PlatformId,
        from: Rect,
        to: Rect,
        lift: Vec2,
    },
    /// The lightning is off. The bird that flings the player skips ahead.
    LightningGone,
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
    /// `Lightning.P_Shatter`
    Shatter,
    /// `LightningBreakerBox.P_Smash`
    Smash,
    /// `LightningBreakerBox.P_Sparks`
    Sparks,
}

/// How the player comes into a room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrival {
    /// They start, continue or respawn there.
    Spawn,
    /// They walk in from the room before.
    Transition,
}

/// Settings that can change at any time.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    /// The assist option.
    pub invincible: bool,
    /// The accessibility setting.
    pub disable_flashes: bool,
}

// Arithmetic. The original works out a whole expression in 64 bits and rounds
// what it stores or passes on to 32. That decides on which tick things happen.

fn wide(value: f32) -> f64 {
    f64::from(value)
}

fn approach(value: f32, target: f32, step: f32) -> f32 {
    if value > target {
        (wide(value) - wide(step)).max(wide(target)) as f32
    } else {
        (wide(value) + wide(step)).min(wide(target)) as f32
    }
}

fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    (wide(from) + (wide(to) - wide(from)) * wide(amount)) as f32
}

/// `value` plus the part of a tick's length given by `rate`.
fn advance(value: f32, rate: f32) -> f32 {
    (wide(value) + wide(DELTA) * wide(rate)) as f32
}

fn sine_in_out(at: f32) -> f32 {
    let cosine = (wide(PI) * wide(at)).cos() as f32;
    (-wide(cosine) / 2.0 + 0.5) as f32
}

/// From 0 up to but not including 1.
fn fraction(random: &mut Random) -> f32 {
    (f64::from(random.next()) * (1.0 / f64::from(i32::MAX))) as f32
}

fn between(random: &mut Random, low: f32, high: f32) -> f32 {
    low + fraction(random) * (high - low)
}

fn turn_right(vector: Vec2) -> Vec2 {
    vec2(-vector.y, vector.x)
}

// Lightning

/// A rectangle of lightning.
#[derive(Clone, Debug)]
pub struct Field {
    /// Its top left. This is on whole pixels only if it stays in place.
    pub position: Vec2,
    pub width: i32,
    pub height: i32,
    /// Off well outside the view, where it neither shows nor kills.
    pub is_on: bool,
    /// When it looks whether it is in view.
    offset: f32,
    patrol: Option<Patrol>,
    /// Harmless from the moment that a box breaks.
    disappears: bool,
    /// Gone as of the next tick.
    is_gone: bool,
    /// It stays behind in the room that the player walks out of.
    is_left_behind: bool,
}

/// There and back between two places.
#[derive(Clone, Debug)]
struct Patrol {
    from: Vec2,
    to: Vec2,
    seconds: f32,
    step: PatrolStep,
}

#[derive(Clone, Copy, Debug)]
enum PatrolStep {
    /// A tick that it takes to set off, once at each end.
    Turn,
    Start,
    /// From 0 to 1, before easing.
    Go(f32),
}

impl Patrol {
    /// Returns where it is now, if that changes.
    fn update(&mut self) -> Option<Vec2> {
        let at = match self.step {
            PatrolStep::Turn => {
                self.step = PatrolStep::Start;
                return None;
            }
            PatrolStep::Start => 0.0,
            PatrolStep::Go(at) => {
                (wide(at) + wide(DELTA) / wide(self.seconds)).clamp(0.0, 1.0) as f32
            }
        };
        let eased = sine_in_out(at);
        let place = vec2(
            lerp(self.from.x, self.to.x, eased),
            lerp(self.from.y, self.to.y, eased),
        );
        self.step = PatrolStep::Go(at);
        if at >= 1.0 {
            std::mem::swap(&mut self.from, &mut self.to);
            self.step = PatrolStep::Turn;
        }
        Some(place)
    }
}

impl Field {
    // What it touches with is a pixel smaller on each side than it looks.

    fn left(&self) -> f32 {
        self.position.x + 1.0
    }

    fn top(&self) -> f32 {
        self.position.y + 1.0
    }

    fn right(&self) -> f32 {
        self.position.x + (self.width - 1) as f32
    }

    fn bottom(&self) -> f32 {
        self.position.y + (self.height - 1) as f32
    }

    fn touches(&self, area: PlayerRect) -> bool {
        self.left() < area.right() as f32
            && self.right() > area.x as f32
            && self.top() < area.bottom() as f32
            && self.bottom() > area.y as f32
    }

    fn check_view(&mut self, camera: maps::Point) {
        let Vec2 { x, y } = self.position;
        self.is_on = x + (self.width - 2) as f32 > camera.x - 16.0
            && y + (self.height - 2) as f32 > camera.y - 16.0
            && x < camera.x + WIDTH as f32 + 16.0
            && y < camera.y + HEIGHT as f32 + 16.0;
    }

    fn update(&mut self, clock: f32, camera: maps::Point) {
        if self.is_on && calc::scene_interval_from(clock, DELTA, 0.25, self.offset) {
            self.check_view(camera);
        }
        if !self.is_on && calc::scene_interval_from(clock, DELTA, 0.05, self.offset) {
            self.check_view(camera);
        }
        if let Some(place) = self.patrol.as_mut().and_then(Patrol::update) {
            self.position = place;
        }
    }

    fn shatter(&self, effects: &mut Vec<Effect>) {
        for x in (4..self.width - 2).step_by(8) {
            for y in (4..self.height - 2).step_by(8) {
                effects.push(Effect::Particles {
                    kind: Particle::Shatter,
                    count: 1,
                    at: vec2(self.left() + x as f32, self.top() + y as f32),
                    spread: vec2(3.0, 3.0),
                    angle: None,
                });
            }
        }
    }
}

// Breaker boxes

/// An image of the gameplay atlas, for `Atlas::frame`. `mirrored` is as the map
/// has it, and `at` is where its middle goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Picture {
    pub path: &'static str,
    pub image: usize,
    pub at: Vec2,
    pub scale: Vec2,
    pub mirrored: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Look {
    Idle,
    Opening,
    Opened,
    /// It is gone long before this ends.
    Breaking,
}

impl Look {
    /// The path, the first image and how many there are.
    fn clip(self) -> (&'static str, usize, usize) {
        match self {
            Look::Idle => ("objects/breakerBox/idle", 0, 1),
            Look::Opening => ("objects/breakerBox/open", 1, 3),
            Look::Opened => ("objects/breakerBox/opened", 0, 16),
            Look::Breaking => ("objects/breakerBox/break", 0, 17),
        }
    }

    fn delay(self) -> f32 {
        if self == Look::Idle { 0.1 } else { 0.06 }
    }
}

/// A box that floats and breaks at the second dash.
#[derive(Clone, Debug)]
pub struct BreakerBox {
    pub id: i32,
    pub platform: PlatformId,
    /// Set once it is broken, and then it lasts as long as the lightning.
    ending: Option<Ending>,
    /// Whether it turns lightning off for good, by [`FLAG`].
    sets_flag: bool,
    mirrored: bool,
    /// Its top left on the map.
    home: Vec2,
    /// Its middle, as it is drawn.
    middle: Vec2,
    spikes: Spiked,
    was_hit: bool,
    /// The angle of its bob, up to four turns, and how fast it goes.
    bob: f32,
    bob_rate: f32,
    /// How far it has sunk under the player, from 0 to 1.
    sunk: f32,
    recoil: Recoil,
    /// Until it opens, after the first hit.
    shake_timer: f32,
    shake: Vec2,
    makes_sparks: bool,
    smashes: bool,
    look: Look,
    image: usize,
    look_timer: f32,
    scale: Vec2,
    pulse: Option<Pulse>,
}

/// Which sides have spikes, and so do not take a dash.
#[derive(Clone, Copy, Debug, Default)]
struct Spiked {
    left: bool,
    right: bool,
    up: bool,
    down: bool,
}

impl Spiked {
    fn blocks(self, direction: (i32, i32)) -> bool {
        match direction {
            (1, 0) => self.left,
            (-1, 0) => self.right,
            (0, 1) => self.up,
            (0, -1) => self.down,
            _ => false,
        }
    }
}

/// The wiggle after the first hit.
#[derive(Clone, Copy, Debug, Default)]
struct Recoil {
    direction: Vec2,
    value: f32,
    /// From 1 down to 0.
    left: f32,
    angle: f32,
}

impl Recoil {
    fn update(&mut self) {
        if self.left <= 0.0 {
            return;
        }
        // Half a turn in the second that it lasts.
        self.angle = advance(self.angle, PI);
        self.left = ((wide(self.left) - wide(DELTA)) as f32).max(0.0);
        self.value = (wide(wide(self.angle).cos() as f32) * wide(self.left)) as f32;
    }
}

/// The lightning flares up and dies down after the first hit.
#[derive(Clone, Copy, Debug)]
enum Pulse {
    Up(f32),
    Down(f32),
}

impl BreakerBox {
    pub const DEPTH: i32 = -9000;
    pub const SIZE: i32 = 32;
    /// The original's number for how it sounds underfoot.
    pub const SURFACE: i32 = 9;

    const SHAKE_TIME: f32 = 0.2;
    const SPARKS_REACH: Vec2 = vec2(12.0, 12.0);

    fn new(entity: &Entity, room: &Room, world: &mut World) -> BreakerBox {
        let home = place(room, entity.position);
        let flag = |key| entity.attributes.bool(key).unwrap_or(false);
        let size = Self::SIZE;
        let area = Rect::new(home.x as i32, home.y as i32, size, size);
        let platform = world.add_solid(area);
        world.set_surface_sound(platform, Self::SURFACE);
        BreakerBox {
            id: entity.id,
            platform,
            ending: None,
            sets_flag: flag("flag"),
            mirrored: flag("flipX"),
            home,
            middle: home + vec2(16.0, 16.0),
            spikes: Spiked::find(room, area),
            was_hit: false,
            bob: 0.0,
            bob_rate: 1.0,
            sunk: 0.0,
            recoil: Recoil::default(),
            shake_timer: 0.0,
            shake: Vec2::ZERO,
            makes_sparks: false,
            smashes: false,
            look: Look::Idle,
            image: 0,
            look_timer: 0.0,
            scale: vec2(1.0, 1.0),
            pulse: None,
        }
    }

    pub fn picture(&self) -> Picture {
        let (path, first, _) = self.look.clip();
        Picture {
            path,
            image: first + self.image,
            at: self.middle + self.shake,
            scale: self.scale,
            mirrored: self.mirrored,
        }
    }

    fn show(&mut self, look: Look) {
        self.look = look;
        self.image = 0;
        self.look_timer = 0.0;
    }

    fn update_look(&mut self) {
        self.look_timer += DELTA;
        if self.look_timer < self.look.delay() {
            return;
        }
        self.look_timer -= self.look.delay();
        self.image += 1;
        if self.image < self.look.clip().2 {
            return;
        }
        self.image = 0;
        if self.look == Look::Opening {
            self.look = Look::Opened;
            self.makes_sparks = true;
        }
    }

    fn smash(&self, direction: Vec2, effects: &mut Vec<Effect>) {
        // From 4 pixels to that side of the middle, along the whole side.
        let along = turn_right(direction);
        effects.push(Effect::Particles {
            kind: Particle::Smash,
            count: 18,
            at: self.middle + direction * 4.0,
            spread: vec2(along.x.abs() * 13.0, along.y.abs() * 13.0),
            angle: Some(direction.y.atan2(direction.x)),
        });
    }

    fn smash_both(&self, direction: Vec2, effects: &mut Vec<Effect>) {
        let along = turn_right(direction);
        self.smash(along, effects);
        self.smash(along * -1.0, effects);
    }

    fn hit(&mut self, direction: Vec2, effects: &mut Vec<Effect>) {
        effects.push(Effect::Shake { direction });
        let squash = |along: f32, across: f32| {
            (1.0 + wide(across.abs()) * wide(0.4) - wide(along.abs()) * wide(0.4)) as f32
        };
        self.scale = vec2(
            squash(direction.x, direction.y),
            squash(direction.y, direction.x),
        );
        let corner = self.middle - vec2(16.0, 16.0);
        let hit_sound = |event| Effect::HitSound {
            entity_id: self.id,
            event,
            position: corner,
        };
        if !self.was_hit {
            self.was_hit = true;
            effects.push(hit_sound(Some(
                "event:/new_content/game/10_farewell/fusebox_hit_1",
            )));
            effects.push(Effect::Freeze(0.1));
            self.shake_timer = Self::SHAKE_TIME;
            self.recoil = Recoil {
                direction,
                value: 1.0,
                left: 1.0,
                angle: 0.0,
            };
            self.smashes = true;
            self.pulse = Some(Pulse::Up(0.0));
            return;
        }
        effects.push(hit_sound(None));
        effects.push(Effect::Sound {
            event: "event:/new_content/game/10_farewell/fusebox_hit_2",
            position: corner,
        });
        effects.push(Effect::Freeze(0.2));
        effects.push(Effect::Quake { x: self.middle.x });
        self.ending = Some(Ending::Start);
        self.shake_timer = 0.0;
        self.shake = Vec2::ZERO;
        self.pulse = None;
        self.show(Look::Breaking);
        effects.push(Effect::FixturesGone(self.platform));
        if self.sets_flag {
            effects.push(Effect::SetFlag(FLAG));
        }
        effects.push(Effect::BoxBroke { entity_id: self.id });
        self.smash_both(direction, effects);
    }

    /// Runs its parts, which come before the box itself moves.
    fn update_parts(&mut self, clock: f32, random: &mut Random) {
        self.update_look();
        let step = wide(TAU) * 0.5 * wide(self.bob_rate) * wide(DELTA);
        let turns = wide(PI * 8.0);
        self.bob = ((wide((wide(self.bob) + step) as f32) + turns) % turns) as f32;
        self.recoil.update();
        if self.shake_timer > 0.0 && calc::scene_interval(clock, DELTA, 0.05) {
            let mut offset = || [-1.0, -1.0, 0.0, 1.0, 1.0][random.below(5)];
            self.shake = vec2(offset(), offset());
        }
    }

    fn update(&mut self, clock: f32, mover: &mut Mover) {
        if self.makes_sparks && calc::scene_interval(clock, DELTA, 0.03) {
            mover.effects.push(Effect::Particles {
                kind: Particle::Sparks,
                count: 1,
                at: self.middle,
                spread: Self::SPARKS_REACH,
                angle: None,
            });
        }
        if self.shake_timer > 0.0 {
            self.shake_timer -= DELTA;
            if self.shake_timer <= 0.0 {
                self.shake = Vec2::ZERO;
                self.scale = vec2(1.2, 1.2);
                self.show(Look::Opening);
            }
        }
        if self.ending.is_none() {
            let ridden = mover.player_rides(self.platform);
            let sink_step = (2.0 * wide(DELTA)) as f32;
            self.sunk = approach(self.sunk, f32::from(u8::from(ridden)), sink_step);
            self.bob_rate = lerp(1.0, 0.5, self.sunk);
            let bob = wide(wide(self.bob).sin() as f32) * wide(lerp(4.0, 2.0, self.sunk));
            let y = (wide(self.home.y) + wide(self.sunk) * 6.0 + bob) as f32;
            let push = self.recoil.direction * self.recoil.value * 12.0;
            mover.move_to(self.platform, Axis::X, self.home.x + push.x);
            mover.move_to(self.platform, Axis::Y, y + push.y);
            let platform = existing(mover.world, self.platform);
            platform.lift_speed = [0.0; 2];
            let (x, y) = (platform.rect.x as f32, platform.rect.y as f32);
            self.middle = vec2(x + 16.0, y + 16.0);
            if std::mem::take(&mut self.smashes) {
                self.smash_both(self.recoil.direction, mover.effects);
            }
        }
        let scale_step = (wide(DELTA) * 4.0) as f32;
        self.scale.x = approach(self.scale.x, 1.0, scale_step);
        self.scale.y = approach(self.scale.y, 1.0, scale_step);
    }
}

impl Spiked {
    fn find(room: &Room, area: Rect) -> Spiked {
        let touches = |x: i32, y: i32| {
            let moved = Rect::new(area.x + x, area.y + y, area.width, area.height);
            let mut spikes = room.entities.iter().filter_map(|entity| {
                let at = place(room, entity.position);
                let (x, y) = (at.x as i32, at.y as i32);
                Some(match entity.name.as_str() {
                    "spikesUp" => Rect::new(x, y - 3, entity.width, 3),
                    "spikesDown" => Rect::new(x, y, entity.width, 3),
                    "spikesLeft" => Rect::new(x - 3, y, 3, entity.height),
                    "spikesRight" => Rect::new(x, y, 3, entity.height),
                    _ => return None,
                })
            });
            spikes.any(|spikes| spikes.overlaps(moved))
        };
        Spiked {
            left: touches(-1, 0),
            right: touches(1, 0),
            up: touches(0, -1),
            down: touches(0, 1),
        }
    }
}

// Moving a box with its rider

/// What the player can collide with while a box moves them.
struct Solids<'a>(&'a World);

impl PlayerWorld for Solids<'_> {
    fn bounds(&self) -> PlayerRect {
        PlayerRect::default()
    }

    fn solid_in(&self, area: PlayerRect) -> Option<SolidId> {
        let area = Rect::new(area.x, area.y, area.width, area.height);
        self.0.solid_at(area).map(|_| SolidId(0))
    }

    fn solid(&self, _: SolidId) -> Option<Solid> {
        None
    }

    fn jump_throughs_in(&self, area: PlayerRect) -> Vec<PlayerRect> {
        let area = Rect::new(area.x, area.y, area.width, area.height);
        let one_ways = self.0.one_ways_at(area);
        one_ways.map(|platform| to_player(platform.rect)).collect()
    }
}

fn to_player(rect: Rect) -> PlayerRect {
    PlayerRect::new(rect.x, rect.y, rect.width, rect.height)
}

fn existing(world: &mut World, id: PlatformId) -> &mut Platform {
    world
        .platform_mut(id)
        .expect("boxes last as long as their room")
}

struct Mover<'a> {
    world: &'a mut World,
    /// `None` while there is no living player.
    player: Option<&'a mut Player>,
    input: &'a PlayerInput,
    effects: &'a mut Vec<Effect>,
}

impl Mover<'_> {
    fn player_rides(&mut self, id: PlatformId) -> bool {
        let area = to_player(existing(self.world, id).rect);
        let player = self.player.as_ref();
        player.is_some_and(|player| player.is_riding_solid(area))
    }

    fn move_to(&mut self, id: PlatformId, axis: Axis, target: f32) {
        let platform = existing(self.world, id);
        let from = platform.rect;
        let at = match axis {
            Axis::X => from.x,
            Axis::Y => from.y,
        };
        let amount = target - (at as f32 + platform.remainder[axis as usize]);
        // The world's own actors are not used here, so nobody is crushed.
        let _ = self
            .world
            .move_platform(id, axis, amount, amount / DELTA, &mut []);
        let platform = existing(self.world, id);
        let to = platform.rect;
        if to == from {
            return;
        }
        let lift = vec2(platform.lift_speed[0], platform.lift_speed[1]);
        if let Some(player) = &mut self.player {
            // It must not get in the way of a player it moves.
            let was_collidable = std::mem::replace(&mut platform.collidable, false);
            let pixels = (to.x - from.x, to.y - from.y);
            let solids = &mut Solids(self.world);
            // One that lets an invincible player out does not push them either.
            if was_collidable {
                player.solid_moved(solids, self.input, to_player(from), pixels, lift);
            }
            existing(self.world, id).collidable = was_collidable;
        }
        self.effects.push(Effect::BoxMoved {
            platform: id,
            from,
            to,
            lift,
        });
    }
}

// The glow

/// A flash that runs through all of the lightning, on an image that repeats.
#[derive(Clone, Debug)]
struct Bolt {
    color: [u8; 4],
    scale: f32,
    lines: Vec<(Vec2, Vec2)>,
    step: BoltStep,
    /// Until the next step.
    wait: f32,
    is_visible: bool,
    size: f32,
    gap: f32,
    alpha: f32,
    seed: u32,
    flash: f32,
}

#[derive(Clone, Copy, Debug)]
enum BoltStep {
    Rest,
    /// It strikes, and then changes its shape three times.
    Strike(u8),
    /// It goes out for a moment, five times.
    Out(u8),
    /// It comes back fainter each time.
    Back(u8),
}

impl Bolt {
    const IMAGE_SIZE: i32 = 160;

    fn new(color: [u8; 4], scale: f32) -> Bolt {
        Bolt {
            color,
            scale,
            lines: Vec::new(),
            step: BoltStep::Rest,
            wait: 0.0,
            is_visible: false,
            size: 0.0,
            gap: 0.0,
            alpha: 0.0,
            seed: 0,
            flash: 0.0,
        }
    }

    fn update(&mut self, random: &mut Random, flashes: bool) {
        if self.wait > 0.0 {
            self.wait -= DELTA;
        } else {
            self.go_on(random, flashes);
        }
        self.flash = approach(self.flash, 0.0, DELTA * 2.0);
    }

    fn go_on(&mut self, random: &mut Random, flashes: bool) {
        match self.step {
            BoltStep::Rest => {
                self.is_visible = false;
                // The first strike may come at once.
                self.wait = if self.lines.is_empty() {
                    between(random, 0.0, 4.0)
                } else {
                    between(random, 4.0, 8.0)
                };
                self.step = BoltStep::Strike(0);
            }
            BoltStep::Strike(shape) => {
                if shape == 0 {
                    self.lines = Bolt::shape(random);
                    self.flash = 1.0;
                    self.is_visible = true;
                    self.size = 5.0;
                    self.gap = 0.0;
                    self.alpha = 1.0;
                }
                self.seed = random.next() as u32;
                self.wait = 0.1;
                self.step = match shape {
                    3 => BoltStep::Out(0),
                    _ => BoltStep::Strike(shape + 1),
                };
            }
            BoltStep::Out(turn) => {
                self.is_visible &= !flashes;
                self.wait = 0.05 + f32::from(turn) * 0.02;
                self.step = BoltStep::Back(turn);
            }
            BoltStep::Back(turn) => {
                let ease = f32::from(turn) / 5.0;
                self.is_visible = true;
                self.size = (1.0 - ease) * 5.0;
                self.gap = ease;
                self.alpha = 1.0 - ease;
                self.seed = random.next() as u32;
                self.wait = 0.025;
                self.step = match turn {
                    4 => BoltStep::Rest,
                    _ => BoltStep::Out(turn + 1),
                };
            }
        }
    }

    /// Three points amid the image, joined to one another and to six points at
    /// its edges. Those lie in pairs across from each other, so that the bolt
    /// goes on where the image repeats.
    fn shape(random: &mut Random) -> Vec<(Vec2, Vec2)> {
        const SIZE: f32 = Bolt::IMAGE_SIZE as f32;
        let mut ends = Vec::new();
        for _ in 0..3 {
            let mut inside = || (8 + random.below(Bolt::IMAGE_SIZE as usize - 24)) as f32;
            let edges = [
                vec2(0.0, inside()),
                vec2(inside(), 0.0),
                vec2(SIZE, inside()),
                vec2(inside(), SIZE),
            ];
            let end = edges[random.below(edges.len())];
            ends.push(end);
            ends.push(if end.x <= 0.0 || end.x >= SIZE {
                vec2(SIZE - end.x, end.y)
            } else {
                vec2(end.x, SIZE - end.y)
            });
        }
        let mut middle = || between(random, 0.25, 0.75) * SIZE;
        let centers = [(); 3].map(|()| vec2(middle(), middle()));
        let nearest = |end: Vec2| {
            let far = |center: &Vec2| {
                let (x, y) = (center.x - end.x, center.y - end.y);
                x * x + y * y
            };
            let closer = |a: Vec2, b: Vec2| if far(&b) < far(&a) { b } else { a };
            closer(closer(centers[0], centers[1]), centers[2])
        };
        let to_edges = ends.iter().map(|&end| (end, nearest(end)));
        to_edges
            .chain([
                (centers[2], centers[0]),
                (centers[0], centers[1]),
                (centers[1], centers[2]),
            ])
            .collect()
    }

    fn draw(&self, image: &mut [[u8; 4]], flashes: bool) {
        if self.flash > 0.0 && flashes {
            let white = scaled(scaled(scaled([255; 4], self.flash), 0.15), self.scale);
            for pixel in &mut *image {
                runtime::blend(pixel, white);
            }
        }
        if self.is_visible {
            let color = scaled(self.color, self.alpha);
            for &(from, to) in &self.lines {
                self.draw_line(image, from, to, color);
            }
        }
    }

    fn draw_line(&self, image: &mut [[u8; 4]], from: Vec2, to: Vec2, color: [u8; 4]) {
        let mut seed = Seed::of(self.seed, from, to);
        let size = self.size * self.scale;
        let length = (to - from).length();
        let along = (to - from) * (1.0 / length);
        let mut side = turn_right(along);
        // The original draws this number and does not use it.
        seed.between(0.0, TAU);
        let mut last = from;
        let mut gone = 0.0;
        while gone < length {
            gone += seed.between(10.0, 14.0);
            let next = if gone < length {
                from + along * gone + side * seed.between(0.0, 6.0)
            } else {
                to
            };
            let mut end = next;
            if self.gap > 0.0 {
                end = last + (next - last) * (1.0 - self.gap);
                stroke(image, last, next + along, size * 0.5, color);
            }
            stroke(image, last, end + along, size, color);
            last = next;
            side = side * -1.0;
        }
    }
}

/// The source of the small wiggles, which come out alike as long as the seed
/// does not change.
struct Seed(u32);

impl Seed {
    fn of(seed: u32, from: Vec2, to: Vec2) -> Seed {
        // .NET's hash of a number is its bits, or 0 for both zeros.
        let hash = |part: f32| if part == 0.0 { 0 } else { part.to_bits() };
        let parts = [from.x, from.y, to.x, to.y];
        Seed(parts.into_iter().map(hash).fold(seed, u32::wrapping_add))
    }

    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0
    }

    fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (self.next() & 0x3ff) as f32 / 1024.0 * (high - low)
    }
}

/// A part of the lightning's outline, up to 9 tiles long.
#[derive(Clone, Debug)]
struct Edge {
    /// An index into [`Lightning::fields`].
    field: usize,
    is_visible: bool,
    /// Its ends, from the field's position.
    from: Vec2,
    to: Vec2,
}

impl Edge {
    fn is_in_view(&self, field: &Field, camera: maps::Point) -> bool {
        let (left, top) = (camera.x.floor() - 4.0, camera.y.floor() - 4.0);
        let Vec2 { x, y } = field.position;
        left < x + self.from.x.max(self.to.x)
            && left + (WIDTH + 8) as f32 > x + self.from.x.min(self.to.x)
            && top < y + self.from.y.max(self.to.y)
            && top + (HEIGHT + 8) as f32 > y + self.from.y.min(self.to.y)
    }
}

/// The end of the lightning, once a box breaks.
#[derive(Clone, Copy, Debug)]
enum Ending {
    Start,
    /// It grows brighter, up to 1.
    Flare(f32),
    /// It is gone but for the light, up to 1.
    Fade(f32),
}

// The level

/// The lightning of a level, and the breaker boxes of its current room.
#[derive(Clone)]
pub struct Lightning {
    pub options: Options,
    fields: Vec<Field>,
    boxes: Vec<BreakerBox>,
    /// Lightning shares the player's depth, and there the original moves whoever
    /// got that depth first. That is the player only if they walked in, and only
    /// until something draws them at another depth for a while.
    player_leads: bool,
    /// Whether a box gave the player their dashes back in this tick.
    refills: bool,
    /// What a dash into a box did, until the player's move is over.
    effects: Vec<Effect>,

    /// World tiles with lightning, which the outline goes around. They stay put
    /// when the lightning moves.
    tiles: HashSet<(i32, i32)>,
    edges: Vec<Edge>,
    /// The outline is out of date.
    is_dirty: bool,
    bolts: Vec<Bolt>,
    /// The seeds of the outline and of the arcs that leap out of it.
    edge_seed: u32,
    leap_seed: u32,
    keeps_seeds: bool,
    /// From 0 to 1, how white it all is.
    fade: f32,
    glitch: f32,
    bloom: f32,
    /// For looks alone. The original shares one sequence with the whole game.
    random: Random,
}

impl Default for Lightning {
    fn default() -> Lightning {
        Lightning::new()
    }
}

impl Lightning {
    /// It lies over the ground and nearly everything else.
    pub const DEPTH: i32 = -1_000_100;
    const COLORS: [[u8; 4]; 2] = [[0xfc, 0xf5, 0x79, 255], [0x8c, 0xf7, 0xe2, 255]];

    /// That of a level that has yet to load its first room.
    pub fn new() -> Lightning {
        let pair = [
            Bolt::new(Self::COLORS[0], 1.0),
            Bolt::new(Self::COLORS[1], 0.35),
        ];
        Lightning {
            options: Options::default(),
            fields: Vec::new(),
            boxes: Vec::new(),
            player_leads: false,
            refills: false,
            effects: Vec::new(),
            tiles: HashSet::new(),
            edges: Vec::new(),
            is_dirty: false,
            bolts: pair.iter().cycle().take(8).cloned().collect(),
            edge_seed: 0,
            leap_seed: 0,
            keeps_seeds: false,
            fade: 0.0,
            glitch: 0.0,
            bloom: 1.0,
            random: Random::new(0),
        }
    }

    /// Loads `room` and adds its boxes to `world`. `is_disabled` is whether the
    /// session has [`FLAG`]. Do this once `world` is rid of the last room.
    pub fn enter(&mut self, room: &Room, is_disabled: bool, arrival: Arrival, world: &mut World) {
        self.keeps_seeds = false;
        self.fade = 0.0;
        self.player_leads = arrival == Arrival::Transition;
        // A broken box goes on into the next room until the lightning is gone.
        self.boxes.retain(|it| it.ending.is_some());
        match arrival {
            Arrival::Spawn => {
                self.boxes.clear();
                self.effects.clear();
                self.refills = false;
                self.glitch = 0.0;
                self.remove(|_| true);
            }
            Arrival::Transition => {
                for field in &mut self.fields {
                    field.is_left_behind = true;
                }
            }
        }
        let mut random = Random::new(room.name.encode_utf16().map(i32::from).sum());
        let making = Making {
            area: FAREWELL,
            room: &room.name,
            lightning_off: is_disabled,
        };
        for entity in &room.entities {
            let mut own = random.clone();
            pass_over(entity, making, &mut random);
            let flag = |key| entity.attributes.bool(key).unwrap_or(false);
            match entity.name.as_str() {
                "lightning" if flag("perLevel") || !is_disabled => {
                    let position = place(room, entity.position);
                    let patrol = entity.nodes.first().map(|node| Patrol {
                        from: position,
                        to: place(room, *node),
                        seconds: entity.attributes.float("moveTime").unwrap_or(0.0),
                        step: PatrolStep::Turn,
                    });
                    self.add(Field {
                        position,
                        width: entity.width,
                        height: entity.height,
                        is_on: true,
                        offset: fraction(&mut own),
                        patrol,
                        disappears: false,
                        is_gone: false,
                        is_left_behind: false,
                    });
                }
                "lightningBlock" if !(flag("flag") && is_disabled) => {
                    self.boxes.push(BreakerBox::new(entity, room, world));
                }
                _ => {}
            }
        }
    }

    /// All of the lightning, that of the last room included until the
    /// transition ends.
    pub fn fields(&self) -> &[Field] {
        &self.fields
    }

    /// The boxes, to draw at [`BreakerBox::DEPTH`].
    pub fn boxes(&self) -> &[BreakerBox] {
        &self.boxes
    }

    /// Whether there is any lightning, which birds wait for.
    pub fn is_there(&self) -> bool {
        !self.fields.is_empty()
    }

    /// How strongly the picture is torn, from 0 to 1.
    pub fn glitch(&self) -> f32 {
        self.glitch
    }

    /// What to multiply the level's bloom by.
    pub fn bloom(&self) -> f32 {
        self.bloom
    }

    // The tick. `clock` is how long the level has run, across rooms, counting
    // this tick. `camera` is the view's top left, not rounded.

    /// Runs what comes before the player's update. `player` is `None` while
    /// they are dead.
    pub fn before_player(&mut self, player: Option<&Player>, clock: f32, camera: maps::Point) {
        self.remove(|field| field.is_gone);
        let is_elsewhere = player.is_some_and(|player| {
            matches!(
                player.state(),
                State::DreamDash | State::CassetteFlight | State::Respawn
            )
        });
        self.player_leads &= !is_elsewhere;
        if !self.player_leads {
            self.update_fields(clock, camera);
        }
    }

    /// For [`PlayerWorld::dashed_into`]. Returns `None` for platforms of other
    /// modules.
    pub fn dashed_into(
        &mut self,
        world: &mut World,
        platform: PlatformId,
        direction: (i32, i32),
    ) -> Option<DashCollision> {
        let mut boxes = self.boxes.iter_mut();
        let hit = boxes.find(|it| it.platform == platform && it.ending.is_none())?;
        if hit.spikes.blocks(direction) && !self.options.invincible {
            return Some(DashCollision::Normal);
        }
        let (x, y) = direction;
        hit.hit(vec2(x as f32, y as f32), &mut self.effects);
        if hit.ending.is_some() {
            // The player's move goes on through where it was.
            existing(world, platform).collidable = false;
            self.refills = true;
        }
        Some(DashCollision::Rebound)
    }

    /// Whether lightning kills the player, and which way it knocks them.
    #[must_use]
    pub fn touch(&self, player: &Player) -> Option<Vec2> {
        if self.options.invincible {
            return None;
        }
        let area = player.hurtbox();
        let mut fields = self.fields.iter();
        let field = fields.find(|it| it.is_on && !it.disappears && it.touches(area))?;
        let is_right = player.place().x > field.position.x;
        Some(vec2(if is_right { 1.0 } else { -1.0 }, 0.0))
    }

    /// Runs what comes after the player's update. `player` is `None` while they
    /// are dead, and `camera` is where they have moved it.
    #[must_use]
    pub fn update(
        &mut self,
        world: &mut World,
        mut player: Option<&mut Player>,
        input: &PlayerInput,
        clock: f32,
        camera: maps::Point,
    ) -> Vec<Effect> {
        let mut effects = std::mem::take(&mut self.effects);
        if std::mem::take(&mut self.refills)
            && let Some(player) = &mut player
        {
            player.refill_dash();
        }
        if self.player_leads {
            self.update_fields(clock, camera);
        }
        let mut boxes = std::mem::take(&mut self.boxes);
        boxes.retain_mut(|it| {
            it.update_parts(clock, &mut self.random);
            self.update_pulse(&mut it.pulse);
            if let Some(ending) = it.ending {
                it.ending = self.end(ending, camera, &mut effects);
                if it.ending.is_none() {
                    world.remove(it.platform);
                    return false;
                }
            }
            let mut mover = Mover {
                world,
                player: player.as_deref_mut(),
                input,
                effects: &mut effects,
            };
            it.update(clock, &mut mover);
            true
        });
        self.boxes = boxes;
        self.update_glow(clock, camera);
        effects
    }

    /// Runs while the player walks in from another room.
    #[must_use]
    pub fn update_transition(&mut self, clock: f32, camera: maps::Point) -> Vec<Effect> {
        self.update_glow(clock, camera);
        std::mem::take(&mut self.effects)
    }

    /// Does away with the lightning of the room before, as a transition ends.
    pub fn finish_transition(&mut self) {
        self.remove(|field| field.is_left_behind);
    }

    /// Looks at once what is in view, after a scene that was skipped has moved
    /// the camera. That is `CheckLightning` in `farewell`.
    pub fn check_view(&mut self, camera: maps::Point) {
        for field in &mut self.fields {
            field.check_view(camera);
        }
        for edge in &mut self.edges {
            edge.is_visible = edge.is_in_view(&self.fields[edge.field], camera);
        }
    }

    fn update_fields(&mut self, clock: f32, camera: maps::Point) {
        for field in &mut self.fields {
            field.update(clock, camera);
        }
    }

    fn update_pulse(&mut self, pulse: &mut Option<Pulse>) {
        let Some(now) = *pulse else {
            return;
        };
        let (strength, next) = match now {
            Pulse::Up(at) if at < 1.0 => (at, Some(Pulse::Up(advance(at, 8.0)))),
            Pulse::Up(_) => (1.0, Some(Pulse::Down(advance(1.0, -8.0)))),
            Pulse::Down(at) if at > 0.0 => (at, Some(Pulse::Down(advance(at, -8.0)))),
            Pulse::Down(_) => (0.0, None),
        };
        *pulse = next;
        self.glitch = lerp(0.0, 0.075, strength);
        self.bloom = lerp(1.0, 1.2, strength);
        self.fade = strength * 0.2;
    }

    fn flare(&mut self, strength: f32) {
        self.glitch = lerp(0.0, 0.15, strength);
        self.bloom = lerp(1.0, 1.5, strength);
        self.fade = strength * 0.6;
    }

    /// Goes on with the end of the lightning. Returns `None` once it is over.
    fn end(
        &mut self,
        step: Ending,
        camera: maps::Point,
        effects: &mut Vec<Effect>,
    ) -> Option<Ending> {
        match step {
            Ending::Start => {
                let (left, top) = (camera.x.floor(), camera.y.floor());
                for field in &mut self.fields {
                    field.disappears = true;
                    field.is_gone = field.right() < left
                        || field.bottom() < top
                        || field.left() > left + WIDTH as f32
                        || field.top() > top + HEIGHT as f32;
                }
                self.keeps_seeds = true;
                self.flare(0.0);
                Some(Ending::Flare(advance(0.0, 4.0)))
            }
            Ending::Flare(at) if at < 1.0 => {
                self.flare(at);
                Some(Ending::Flare(advance(at, 4.0)))
            }
            Ending::Flare(_) => {
                effects.push(Effect::Shake {
                    direction: Vec2::ZERO,
                });
                let fields = self.fields.iter();
                for field in fields.filter(|field| field.disappears && !field.is_gone) {
                    field.shatter(effects);
                }
                self.flare(1.0);
                Some(Ending::Fade(advance(0.0, 8.0)))
            }
            Ending::Fade(at) if at < 1.0 => {
                self.flare((1.0 - wide(at)) as f32);
                Some(Ending::Fade(advance(at, 8.0)))
            }
            Ending::Fade(_) => {
                self.flare(0.0);
                for field in &mut self.fields {
                    field.is_gone |= field.disappears;
                }
                effects.push(Effect::LightningGone);
                None
            }
        }
    }

    // The outline

    /// The tiles that lightning covers where it is now.
    fn tiles_of(field: &Field) -> impl Iterator<Item = (i32, i32)> + use<> {
        // Towards zero, as the original has it. All of the lightning in the
        // game's maps starts on whole tiles.
        let start = |at: f32| at as i32 / TILE_SIZE;
        let end = |edge: f32| (edge / TILE_SIZE as f32).ceil() as i32;
        let rows = start(field.position.y)..end(field.bottom());
        let columns = start(field.position.x)..end(field.right());
        columns.flat_map(move |x| rows.clone().map(move |y| (x, y)))
    }

    fn add(&mut self, field: Field) {
        self.tiles.extend(Self::tiles_of(&field));
        self.fields.push(field);
        self.is_dirty = true;
    }

    fn remove(&mut self, goes: impl Fn(&Field) -> bool) {
        if !self.fields.iter().any(&goes) {
            return;
        }
        for field in self.fields.iter().filter(|field| goes(field)) {
            for tile in Self::tiles_of(field) {
                self.tiles.remove(&tile);
            }
        }
        // The outline of what stays shows until it is made again.
        let mut places = Vec::new();
        let mut kept = 0;
        for field in &self.fields {
            let stays = !goes(field);
            places.push(stays.then_some(kept));
            kept += usize::from(stays);
        }
        self.edges.retain_mut(|edge| {
            let place = places[edge.field];
            edge.field = place.unwrap_or_default();
            place.is_some()
        });
        self.fields.retain(|field| !goes(field));
        if self.fields.is_empty() {
            self.tiles.clear();
        }
        self.is_dirty = true;
    }

    fn rebuild_edges(&mut self) {
        self.is_dirty = false;
        self.edges.clear();
        let inside = |x: i32, y: i32| self.tiles.contains(&(x, y));
        for (index, field) in self.fields.iter().enumerate() {
            for (x, y) in Self::tiles_of(field) {
                for (out_x, out_y) in [(0, -1), (0, 1), (-1, 0), (1, 0)] {
                    let (on_x, on_y) = (-out_y, out_x);
                    // Only a tile at the side of the area, and the first of its
                    // row, starts an edge.
                    if inside(x + out_x, y + out_y)
                        || (inside(x - on_x, y - on_y)
                            && !inside(x + out_x - on_x, y + out_y - on_y))
                    {
                        continue;
                    }
                    let mut add = |from: (i32, i32), to: (i32, i32)| {
                        let corner = |(x, y): (i32, i32)| {
                            let x = x * TILE_SIZE + 4 + (out_x - on_x) * 4;
                            let y = y * TILE_SIZE + 4 + (out_y - on_y) * 4;
                            vec2(x as f32, y as f32) - field.position
                        };
                        self.edges.push(Edge {
                            field: index,
                            is_visible: true,
                            from: corner(from),
                            to: corner(to),
                        });
                    };
                    let mut from = (x, y);
                    let mut to = (x + on_x, y + on_y);
                    let mut length = 1;
                    while inside(to.0, to.1) && !inside(to.0 + out_x, to.1 + out_y) {
                        to = (to.0 + on_x, to.1 + on_y);
                        length += 1;
                        if length > 8 {
                            add(from, to);
                            length = 0;
                            from = to;
                        }
                    }
                    if length > 0 {
                        add(from, to);
                    }
                }
            }
        }
    }

    /// The original runs this at the very end of a tick.
    fn update_glow(&mut self, clock: f32, camera: maps::Point) {
        if self.is_dirty {
            self.rebuild_edges();
        }
        for (index, edge) in self.edges.iter_mut().enumerate() {
            let offset = index as f32 * 0.01;
            let interval = if edge.is_visible { 0.25 } else { 0.05 };
            if calc::scene_interval_from(clock, DELTA, interval, offset) {
                edge.is_visible = edge.is_in_view(&self.fields[edge.field], camera);
            }
        }
        if self.fields.is_empty() {
            return;
        }
        for bolt in &mut self.bolts {
            bolt.update(&mut self.random, !self.options.disable_flashes);
        }
        if !self.keeps_seeds {
            if calc::scene_interval(clock, DELTA, 0.1) {
                self.edge_seed = self.random.next() as u32;
            }
            if calc::scene_interval(clock, DELTA, 0.7) {
                self.leap_seed = self.random.next() as u32;
            }
        }
    }

    // Drawing

    /// Draws the lightning, at [`Lightning::DEPTH`]. `camera` is the view's top
    /// left in world pixels. The boxes are up to the caller.
    pub fn draw(&self, camera: (i32, i32), frame: &mut Frame) {
        if self.fields.iter().any(|field| field.is_on) {
            let image = self.image();
            for field in self.fields.iter().filter(|field| field.is_on) {
                draw_field(field, &image, camera, frame);
            }
        }
        let colors = Self::COLORS.map(|color| mixed(color, [255; 4], self.fade));
        let thickness = 1.0 + self.fade * 3.0;
        let mut leaps = Seed(self.leap_seed);
        for edge in self.edges.iter().filter(|edge| edge.is_visible) {
            let position =
                self.fields[edge.field].position - vec2(camera.0 as f32, camera.1 as f32);
            for (color, more) in colors.into_iter().zip(0..) {
                let seed = Seed::of(self.edge_seed.wrapping_add(more), edge.from, edge.to);
                let ends = (position + edge.from, position + edge.to);
                draw_edge(frame, seed, ends, thickness, color);
            }
            if leaps.next().is_multiple_of(30) {
                let seed = Seed::of(self.edge_seed, edge.from, edge.to);
                let ends = (position + edge.from, position + edge.to);
                draw_leap(frame, seed, ends, colors[1]);
            }
        }
    }

    /// The image that repeats all over the lightning.
    fn image(&self) -> Vec<[u8; 4]> {
        let dim = scaled([0xf7, 0xb2, 0x62, 255], 0.1);
        let size = (Bolt::IMAGE_SIZE * Bolt::IMAGE_SIZE) as usize;
        let mut image = vec![mixed(dim, [255; 4], self.fade); size];
        for bolt in &self.bolts {
            bolt.draw(&mut image, !self.options.disable_flashes);
        }
        image
    }
}

/// Turns a point of the map file into a place in the world.
fn place(room: &Room, point: maps::Point) -> Vec2 {
    vec2(
        room.bounds.x as f32 + point.x,
        room.bounds.y as f32 + point.y,
    )
}

/// The pixels whose middle lies from `low` up to `high`.
fn pixels(low: f32, high: f32) -> std::ops::Range<i32> {
    (low - 0.5).ceil() as i32..(high - 0.5).ceil() as i32
}

/// The image stays where it is in the world while the lightning moves over it,
/// but for the part of a pixel.
fn draw_field(field: &Field, image: &[[u8; 4]], camera: (i32, i32), frame: &mut Frame) {
    let Vec2 { x, y } = field.position;
    let visible = |range: std::ops::Range<i32>, start: i32, size: usize| {
        range.start.max(start)..range.end.min(start + size as i32)
    };
    let texel = |pixel: i32, start: f32| {
        let inside = (pixel as f32 + 0.5 - start).floor() as i32;
        (start as i32 + inside).rem_euclid(Bolt::IMAGE_SIZE)
    };
    for row in visible(pixels(y, y + field.height as f32), camera.1, HEIGHT) {
        for column in visible(pixels(x, x + field.width as f32), camera.0, WIDTH) {
            let from = texel(row, y) * Bolt::IMAGE_SIZE + texel(column, x);
            frame.blend(column - camera.0, row - camera.1, image[from as usize]);
        }
    }
}

/// Draws a crooked line whose bends lie to both sides of the straight one.
fn draw_edge(
    frame: &mut Frame,
    mut seed: Seed,
    (from, to): (Vec2, Vec2),
    thickness: f32,
    color: [u8; 4],
) {
    let length = (to - from).length();
    let along = (to - from) * (1.0 / length);
    let across = turn_right(along);
    let (from, to) = (from + across, to + across);
    let mut side = if seed.next().is_multiple_of(2) {
        -1.0
    } else {
        1.0
    };
    // The original draws this number and does not use it.
    seed.between(0.0, TAU);
    let edge = across * thickness;
    let mut last = from;
    let mut gone = 0.0;
    while gone < length {
        let bend = seed.between(0.0, 4.0);
        gone += 4.0 + bend;
        let next = if gone < length {
            from + along * gone + across * side * bend - across
        } else {
            to
        };
        draw_triangle(frame, [last - edge, next - edge, next + edge], color);
        draw_triangle(frame, [last - edge, next + edge, last], color);
        last = next;
        side = -side;
    }
}

/// Draws an arc that leaps out of an edge.
fn draw_leap(frame: &mut Frame, mut seed: Seed, (from, to): (Vec2, Vec2), color: [u8; 4]) {
    const STEPS: i32 = 10;
    const HEIGHT: f32 = 24.0;
    let along = (to - from) * (1.0 / (to - from).length());
    let across = turn_right(along);
    let control = (to + from) * 0.5 + across * HEIGHT;
    let mut last = from;
    for step in 0..=STEPS {
        let at = step as f32 / STEPS as f32;
        let left = 1.0 - at;
        let mut next = from * (left * left) + control * (2.0 * left * at) + to * (at * at);
        if step != STEPS {
            next += vec2(seed.between(-2.0, 2.0), seed.between(-2.0, 2.0));
        }
        draw_triangle(frame, [last - across, next - across, next], color);
        draw_triangle(frame, [last - across, next, last], color);
        last = next;
    }
}

/// Fills the pixels whose middle lies in a triangle.
fn draw_triangle(frame: &mut Frame, corners: [Vec2; 3], color: [u8; 4]) {
    let [a, b, c] = corners;
    let turn = |from: Vec2, to: Vec2, x: f32, y: f32| {
        (to.x - from.x) * (y - from.y) - (to.y - from.y) * (x - from.x)
    };
    let area = turn(a, b, c.x, c.y);
    if area == 0.0 {
        return;
    }
    let least = |part: fn(&Vec2) -> f32| corners.iter().map(part).fold(f32::MAX, f32::min);
    let most = |part: fn(&Vec2) -> f32| corners.iter().map(part).fold(f32::MIN, f32::max);
    let rows = pixels(
        least(|it| it.y).max(0.0),
        most(|it| it.y).min(HEIGHT as f32) + 1.0,
    );
    for y in rows {
        let columns = pixels(
            least(|it| it.x).max(0.0),
            most(|it| it.x).min(WIDTH as f32) + 1.0,
        );
        for x in columns {
            let is_inside = |(from, to): (Vec2, Vec2)| {
                turn(from, to, x as f32 + 0.5, y as f32 + 0.5) * area.signum() >= 0.0
            };
            // All of these are opaque, so one more pixel along a shared side
            // does not show.
            if [(a, b), (b, c), (c, a)].into_iter().all(is_inside) {
                frame.blend(x, y, color);
            }
        }
    }
}

/// Draws a straight line on the image of the bolts.
fn stroke(image: &mut [[u8; 4]], from: Vec2, to: Vec2, thickness: f32, color: [u8; 4]) {
    let length = (to - from).length();
    if length == 0.0 {
        return;
    }
    let along = (to - from) * (1.0 / length);
    let reach = thickness / 2.0;
    let covered = |a: f32, b: f32| {
        let range = pixels(a.min(b) - reach, a.max(b) + reach);
        range.start.max(0)..range.end.min(Bolt::IMAGE_SIZE)
    };
    for y in covered(from.y, to.y) {
        for x in covered(from.x, to.x) {
            let (dx, dy) = (x as f32 + 0.5 - from.x, y as f32 + 0.5 - from.y);
            let ahead = dx * along.x + dy * along.y;
            let aside = dy * along.x - dx * along.y;
            if (0.0..length).contains(&ahead) && (-reach..reach).contains(&aside) {
                runtime::blend(&mut image[(y * Bolt::IMAGE_SIZE + x) as usize], color);
            }
        }
    }
}

// Colours are premultiplied. The original cuts their parts to whole numbers.

fn scaled(color: [u8; 4], amount: f32) -> [u8; 4] {
    color.map(|part| (f32::from(part) * amount) as u8)
}

fn mixed(from: [u8; 4], to: [u8; 4], amount: f32) -> [u8; 4] {
    std::array::from_fn(|part| lerp(f32::from(from[part]), f32::from(to[part]), amount) as u8)
}
