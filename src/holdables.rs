//! Things the player can pick up, carry and throw: the crystal that holds Theo,
//! the pedestal it first stands on, and gliders. No other object in the
//! original maps can be carried.
//!
//! [`Holdables`] owns one room's worth. Each tick, unless the game is frozen:
//!
//! 1. call [`Holdables::before_player`];
//! 2. update the player, passing on what they do with their hands as below;
//! 3. call [`Holdables::after_player`].
//!
//! While the player moves to another room, call
//! [`Holdables::during_transition`] instead. After any of these, or any other
//! call that may push effects, apply what [`Holdables::take_effects`] returns.
//!
//! What the player does with their hands:
//!
//! * grabbing: [`Holdables::pick_up`], which refuses for a moment after a
//!   release. The player keeps the [`HoldableId`] while they hold it;
//! * at the end of each of their updates, and in transitions:
//!   [`Holdables::carry`], with the position of their hands;
//! * throwing, dropping and dying: [`Holdables::release`];
//! * [`Effect::LetGo`] takes a thing out of their hands. Forget the id then,
//!   and do not call `release`.
//!
//! When any platform moves, call [`Holdables::platform_moved`], just as
//! `Player::solid_moved` or `Player::jump_through_moved`.
//!
//! Positions are world pixels, with y pointing down. A thing's position is the
//! middle of its bottom edge. It can lie between pixels, because hands can.

use crate::motion::Tour;
use crate::entities::Direction;
use crate::maps::{self, Room};
use crate::player::{DELTA, DashCollision, Facing, Vec2, vec2};
use crate::runtime::calc;
use crate::solids::{Platform, PlatformId, PlatformKind, Rect, Surface, World};

/// Every map entity name that [`Holdables::load`] turns into something.
/// It also reads `seekerBarrier`, which destroys gliders, but whoever ports
/// seekers owns that.
pub const HANDLED: [&str; 3] = ["theoCrystal", "theoCrystalPedestal", "glider"];

/// How far a crushed thing may be moved to get free, on each axis.
const SQUEEZE_REACH: i32 = 3;
const RELEASE_REACH: i32 = 10;
/// Seconds without gravity after a release.
const RELEASE_FLOAT_TIME: f32 = 0.1;

const GROUND_FRICTION: f32 = 800.0;
/// How fast things slide off a ledge they hang over.
const LEDGE_SPEED: f32 = 20.0;
const LIFT_JUMP_MULT: f32 = 0.6;
const LIFT_HOP: f32 = -60.0;
const LIFT_FLOAT_TIME: f32 = 0.15;

const SPRING_UP: f32 = -160.0;
const SPRING_SIDE_UP: f32 = -80.0;

const THEO_THROW: f32 = 200.0;
const THEO_GRAVITY: f32 = 800.0;
const THEO_MAX_FALL: f32 = 200.0;
/// Below this vertical speed, gravity is halved.
const THEO_APEX: f32 = 30.0;
const THEO_AIR_FRICTION: f32 = 350.0;
const THEO_BOUNCE_X: f32 = -0.4;
const THEO_BOUNCE_Y: f32 = -0.6;
const THEO_BOUNCE_MIN: f32 = 140.0;
const THEO_SPRING_SIDE: f32 = 220.0;
/// Speed of the push away from room edges and closing gates.
const THEO_NUDGE: f32 = 32.0;
const THEO_KNOCK: f32 = 120.0;
const THEO_REST: f32 = 0.01;
const THEO_DEATH_TIME: f32 = 0.834;
const THEO_HARD_HIT_GAP: f32 = 0.5;
const SWAT_TIME: f32 = 0.1;
const SWAT_FORCE: Vec2 = vec2(0.8, -0.25);
const SCREEN_BOTTOM_BOUNCE: f32 = -300.0;
const TUTORIAL_WAIT: f32 = 0.25;

const GLIDER_THROW: f32 = 100.0;
const GLIDER_GRAVITY: f32 = 200.0;
const GLIDER_MAX_FALL: f32 = 30.0;
const GLIDER_FRICTION: f32 = 40.0;
/// Friction while falling, for a while after it was picked up.
const GLIDER_LOW_FRICTION: f32 = 10.0;
const GLIDER_LOW_FRICTION_TIME: f32 = 0.5;
const GLIDER_SPRING_SIDE: f32 = 160.0;
const GLIDER_BOB_FREQUENCY: f32 = 0.3;
const GLIDER_DEATH_TIME: f32 = 1.0;
/// How far below the room a glider may fall.
const GLIDER_FALL_MARGIN: i32 = 16;
const BUBBLE_POINTS: usize = 24;

/// Higher depths update first and are drawn further back.
const PLAYER_DEPTH: i32 = 0;
const DREAM_DASH_DEPTH: i32 = -12000;
const HELD_DEPTH: i32 = -1;
const THEO_DEPTH: i32 = 100;
const PEDESTAL_DEPTH: i32 = 8998;
const GLIDER_DEPTH: i32 = -5;
const DYING_DEPTH: i32 = -1_000_000;

const THEO_HIT_SIDE: &str = "event:/game/05_mirror_temple/crystaltheo_hit_side";
const THEO_HIT_GROUND: &str = "event:/game/05_mirror_temple/crystaltheo_hit_ground";
const GLIDER_LOOP: &str = "event:/new_content/game/10_farewell/glider_movement";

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

fn clamped_map(value: f32, from: (f32, f32), to: (f32, f32)) -> f32 {
    calc::clamped_map(value, from.0, from.1, to.0, to.1)
}

fn minus(a: Vec2, b: Vec2) -> Vec2 {
    vec2(a.x - b.x, a.y - b.y)
}

/// The vector from `from` to `to` made this long, or zero if it has no
/// direction.
fn away(from: Vec2, to: Vec2, length: f32) -> Vec2 {
    let vector = minus(to, from);
    if vector == Vec2::ZERO {
        return vector;
    }
    // Multiplying by the inverse, as FNA does, rounds unlike dividing.
    vector * (1.0 / vector.length()) * length
}

/// A box whose edges may lie between pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Area {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl Area {
    /// A box given relative to a position.
    fn around(at: Vec2, x: f32, y: f32, width: f32, height: f32) -> Area {
        Area {
            left: at.x + x,
            top: at.y + y,
            right: at.x + (x + width),
            bottom: at.y + (y + height),
        }
    }

    fn overlaps(self, other: Area) -> bool {
        self.left < other.right
            && self.right > other.left
            && self.bottom > other.top
            && self.top < other.bottom
    }

    fn overlaps_platform(self, platform: &Platform, at: Rect) -> bool {
        platform.parts_at(at).any(|part| self.overlaps(part.into()))
    }

    fn overlaps_circle(self, center: Vec2, radius: f32) -> bool {
        let x = f64::from(center.x) - f64::from(center.x.clamp(self.left, self.right));
        let y = f64::from(center.y) - f64::from(center.y.clamp(self.top, self.bottom));
        x * x + y * y < f64::from(radius) * f64::from(radius)
    }
}

impl From<Rect> for Area {
    fn from(rect: Rect) -> Area {
        Area {
            left: rect.x as f32,
            top: rect.y as f32,
            right: rect.right() as f32,
            bottom: rect.bottom() as f32,
        }
    }
}

/// What a moving [`Body`] ran into.
#[derive(Clone, Copy, Debug)]
struct Hit {
    surface: Surface,
    direction: Vec2,
    /// Where the whole movement would have ended.
    target: Vec2,
}

/// The original's `Actor`, for things that can lie between pixels, which
/// [`crate::solids::Actor`] cannot.
#[derive(Clone, Debug)]
struct Body {
    position: Vec2,
    /// Movement still owed, less than a pixel on each axis.
    remainder: Vec2,
    pushable: bool,
    lift_grace: f32,
    lift_now: Vec2,
    lift_last: Vec2,
    lift_timer: f32,
}

impl Body {
    const WIDTH: i32 = 8;
    const HEIGHT: i32 = 10;

    fn new(position: Vec2, lift_grace: f32) -> Body {
        Body {
            position,
            remainder: Vec2::ZERO,
            pushable: true,
            lift_grace,
            lift_now: Vec2::ZERO,
            lift_last: Vec2::ZERO,
            lift_timer: 0.0,
        }
    }

    fn area_at(position: Vec2) -> Area {
        let (width, height) = (Body::WIDTH as f32, Body::HEIGHT as f32);
        Area::around(position, -width / 2.0, -height, width, height)
    }

    fn area(&self) -> Area {
        Body::area_at(self.position)
    }

    fn center(&self) -> Vec2 {
        vec2(self.position.x, self.position.y - Body::HEIGHT as f32 / 2.0)
    }

    fn exact(&self) -> Vec2 {
        self.position + self.remainder
    }

    fn offset(&self, x: i32, y: i32) -> Vec2 {
        self.position + vec2(x as f32, y as f32)
    }

    /// The first solid that the body would touch at `at`, other than `skip`.
    fn solid_at(world: &World, at: Vec2, skip: Option<PlatformId>) -> Option<Surface> {
        let area = Body::area_at(at);
        // The original cuts off the fraction, but only for the terrain.
        let cells = Rect::new(area.left as i32, area.top as i32, Body::WIDTH, Body::HEIGHT);
        if world.terrain().overlaps(cells) {
            return Some(Surface::Terrain);
        }
        world
            .platforms()
            .iter()
            .find(|platform| {
                platform.kind == PlatformKind::Solid
                    && platform.collidable
                    && Some(platform.id) != skip
                    && area.overlaps(platform.rect.into())
            })
            .map(|platform| Surface::Platform(platform.id))
    }

    /// The first one-way platform that the body enters by going from `from` to
    /// `to`.
    fn one_way_entered(
        world: &World,
        from: Vec2,
        to: Vec2,
        skip: Option<PlatformId>,
    ) -> Option<Surface> {
        world
            .platforms()
            .iter()
            .find(|platform| {
                platform.kind == PlatformKind::OneWay
                    && platform.collidable
                    && Some(platform.id) != skip
                    && !Body::area_at(from).overlaps_platform(platform, platform.rect)
                    && Body::area_at(to).overlaps_platform(platform, platform.rect)
            })
            .map(|platform| Surface::Platform(platform.id))
    }

    /// Whether the body would stand on something within `distance` if it were
    /// `x` pixels further right.
    fn is_grounded(&self, world: &World, x: i32, distance: i32) -> bool {
        let from = self.offset(x, 0);
        let to = from + vec2(0.0, distance as f32);
        Body::solid_at(world, to, None).is_some()
            || Body::one_way_entered(world, from, to, None).is_some()
    }

    fn on_ground(&self, world: &World) -> bool {
        self.is_grounded(world, 0, 1)
    }

    fn tick(&mut self, delta: f32) {
        self.lift_now = Vec2::ZERO;
        if self.lift_timer > 0.0 {
            self.lift_timer -= delta;
            if self.lift_timer <= 0.0 {
                self.lift_last = Vec2::ZERO;
            }
        }
    }

    fn lift_speed(&self) -> Vec2 {
        if self.lift_now == Vec2::ZERO {
            self.lift_last
        } else {
            self.lift_now
        }
    }

    fn set_lift_speed(&mut self, speed: Vec2) {
        self.lift_now = speed;
        if speed != Vec2::ZERO {
            self.lift_last = speed;
            self.lift_timer = self.lift_grace;
        }
    }

    fn move_h(&mut self, world: &World, amount: f32) -> Option<Hit> {
        self.remainder.x += amount;
        let pixels = self.remainder.x.round_ties_even();
        self.remainder.x -= pixels;
        self.step_h(world, pixels as i32, None)
    }

    fn move_v(&mut self, world: &World, amount: f32) -> Option<Hit> {
        self.remainder.y += amount;
        let pixels = self.remainder.y.round_ties_even();
        self.remainder.y -= pixels;
        self.step_v(world, pixels as i32, None)
    }

    fn step_h(&mut self, world: &World, pixels: i32, skip: Option<PlatformId>) -> Option<Hit> {
        let target = self.offset(pixels, 0);
        for _ in 0..pixels.abs() {
            let next = self.offset(pixels.signum(), 0);
            if let Some(surface) = Body::solid_at(world, next, skip) {
                self.remainder.x = 0.0;
                return Some(Hit {
                    surface,
                    direction: vec2(pixels.signum() as f32, 0.0),
                    target,
                });
            }
            self.position = next;
        }
        None
    }

    fn step_v(&mut self, world: &World, pixels: i32, skip: Option<PlatformId>) -> Option<Hit> {
        let target = self.offset(0, pixels);
        for _ in 0..pixels.abs() {
            let next = self.offset(0, pixels.signum());
            let surface = Body::solid_at(world, next, skip).or_else(|| {
                (pixels > 0)
                    .then(|| Body::one_way_entered(world, self.position, next, skip))
                    .flatten()
            });
            if let Some(surface) = surface {
                self.remainder.y = 0.0;
                return Some(Hit {
                    surface,
                    direction: vec2(0.0, pixels.signum() as f32),
                    target,
                });
            }
            self.position = next;
        }
        None
    }

    fn move_towards_y(&mut self, world: &World, y: f32, step: f32) {
        let exact = self.exact().y;
        self.move_v(world, approach(exact, y, step) - exact);
    }

    /// Finds the nearest free spot for a crushed body, first around where it
    /// got stuck and then around the end of the push. The order decides which
    /// way it pops out.
    fn squeeze_out(&mut self, world: &World, target: Vec2) -> bool {
        let spot = [self.position, target].into_iter().find_map(|from| {
            (0..=SQUEEZE_REACH)
                .flat_map(|x| (0..=SQUEEZE_REACH).map(move |y| (x, y)))
                .filter(|offset| *offset != (0, 0))
                .flat_map(|(x, y)| [(x, y), (x, -y), (-x, y), (-x, -y)])
                .map(|(x, y)| from + vec2(x as f32, y as f32))
                .find(|spot| Body::solid_at(world, *spot, None).is_none())
        });
        if let Some(spot) = spot {
            self.position = spot;
        }
        spot.is_some()
    }
}

/// The player's name for what they hold, so that no id needs translating. A
/// thing keeps its id for as long as it exists, and [`Holdables`] never uses
/// one again, not even in the rooms after this one.
pub use crate::player::HoldableId;

/// What things need to know about a living player.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Carrier {
    /// Collides with platforms.
    pub hitbox: Rect,
    pub speed: Vec2,
    pub facing: Facing,
    /// The vertical direction they steer a glider in: -1, 0 or 1.
    pub steer_y: i32,
    /// Whether they are in `State::DreamDash`, during which they update last.
    pub dream_dash: bool,
}

/// What the rest of the room is up to this tick.
#[derive(Clone, Copy, Debug)]
pub struct Scene<'a> {
    /// `None` while they are dead or on their way back to the spawn point.
    pub player: Option<Carrier>,
    /// Pixels per second.
    pub wind: Vec2,
    /// Seconds since the chapter began, which time the particles.
    pub time: f32,
    /// Seconds that pass in this tick, fewer while time is slowed.
    pub delta: f32,
    /// The invincibility assist.
    pub invincible: bool,
    /// The session's `foundTheoInCrystal` flag.
    pub found_theo: bool,
    /// What reacts to things that touch it, in the order the map lists them.
    /// Leave out what is hidden, broken or otherwise switched off.
    pub touchables: &'a [Touchable],
}

/// Something that reacts to things that touch it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Touchable {
    Spring {
        rect: Rect,
        /// Which way it throws.
        direction: Direction,
    },
    /// A crystal or dust spinner that stands still. The original's moving
    /// blades and dust do nothing to a crystal.
    Spinner { position: Vec2 },
    /// The big eye at the end of the temple.
    Eyeball { rect: Rect },
    Seeker {
        id: u32,
        /// The 12 by 8 area it attacks with.
        attack: Rect,
        center: Vec2,
        speed_x: f32,
        /// Any state but the one in which it is regenerating.
        vulnerable: bool,
        /// Attacking, or skidding after an attack.
        charging: bool,
    },
    /// Anything that is only told of the touch: touch switches, hearts and
    /// triggers that wait for Theo.
    Sensor { rect: Rect },
}

/// How a solid treats a crystal or a glider that hits it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SolidKind {
    #[default]
    Plain,
    /// Pressed by a hit.
    DashSwitch,
    /// Stops a crystal without a bounce.
    SwapBlock,
    /// Pushes a crystal caught in it towards the player.
    TempleGate,
}

/// The solids that are more than plain walls. The default treats all as plain.
pub trait Machinery {
    fn kind(&self, _solid: PlatformId) -> SolidKind {
        SolidKind::Plain
    }

    /// Something flew into a dash switch: do what a dash in `direction` would.
    /// It must happen at once, before the thing moves on.
    fn press(&mut self, _world: &mut World, _switch: PlatformId, _direction: (i32, i32)) {}
}

/// For rooms without any such solids.
impl Machinery for () {}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ParticleKind {
    /// `TheoCrystal.P_Impact`.
    TheoImpact,
    /// `Glider.P_Glow`.
    GliderGlow,
    /// `Glider.P_Expand`.
    GliderExpand,
    /// `Glider.P_Glide`, behind the player.
    GliderGlide,
    /// `Glider.P_GlideUp`, behind the player.
    GliderGlideUp,
    /// `Glider.P_Platform`. White, and this opaque.
    GliderPlatform { alpha: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rumble {
    /// The weakest: `Climb`, for a short time.
    Climb,
    /// `Medium`, for a short time.
    Short,
    /// `Medium`, for a medium time.
    Medium,
}

/// Something for the rest of the game to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// The player no longer holds this. Forget it, without a call to
    /// [`Holdables::release`].
    LetGo(HoldableId),
    /// Call `Player::die`.
    KillPlayer {
        direction: Vec2,
    },
    /// The touchable at `index` threw something. Its sound has an effect of its
    /// own. Play its animation, and set off the platform it is fixed to.
    SpringBounced {
        index: usize,
    },
    /// Something touches the sensor at `index`. This repeats every tick.
    Touched {
        index: usize,
        by: HoldableId,
        speed: Vec2,
        /// Flying free, which is what it takes to collect a heart.
        dangerous: bool,
    },
    /// The seeker at `index` was hit. It must take this speed and stagger.
    SeekerHit {
        index: usize,
        speed: Vec2,
    },
    /// The crystal broke the big eye at `index`. Start the ending, and call
    /// [`Holdables::shatter_theo`] in it.
    EyeballBroken {
        index: usize,
    },
    Sound {
        event: &'static str,
        position: Vec2,
        parameters: Vec<(&'static str, f32)>,
    },
    /// Play this event until it is stopped. It follows the thing.
    LoopStarted {
        by: HoldableId,
        event: &'static str,
    },
    LoopSet {
        by: HoldableId,
        parameter: &'static str,
        value: f32,
    },
    LoopStopped {
        by: HoldableId,
    },
    Particles {
        kind: ParticleKind,
        count: u32,
        position: Vec2,
        /// How far from `position` they may appear.
        range: Vec2,
        /// Radians. `None` leaves it to the kind.
        angle: Option<f32>,
    },
    /// The burst of lines that `SlashFx.Burst` draws.
    Slash {
        position: Vec2,
        angle: f32,
    },
    Rumble(Rumble),
    /// Pause the game for this many seconds.
    Freeze(f32),
    /// Shake the screen at random.
    Shake,
    /// Flash the screen white.
    Flash,
}

/// Effects in the order they happened.
#[derive(Clone, Debug, Default)]
struct Effects(Vec<Effect>);

impl Effects {
    fn push(&mut self, effect: Effect) {
        self.0.push(effect);
    }

    fn sound(&mut self, event: &'static str, position: Vec2) {
        self.push(Effect::Sound {
            event,
            position,
            parameters: Vec::new(),
        });
    }

    fn particles(&mut self, kind: ParticleKind, count: u32, position: Vec2, range: Vec2) {
        self.push(Effect::Particles {
            kind,
            count,
            position,
            range,
            angle: None,
        });
    }
}

/// The ending in which the crystal floats up and bursts.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shatter {
    Floating {
        progress: f32,
    },
    /// Hanging still, then burst, for this many more seconds.
    Waiting {
        left: f32,
    },
    Burst {
        left: f32,
    },
    Done,
}

/// The crystal that holds Theo.
#[derive(Clone, Debug)]
pub struct Theo {
    /// Whether the pedestal still holds it.
    pub on_pedestal: bool,
    /// From 0 to 1, once it is lost and bursts in place of being drawn.
    pub dying: Option<f32>,
    /// Seconds since the crystal broke open in the ending.
    pub broken_for: Option<f32>,
    shatter: Option<Shatter>,
    /// Where it was before it last moved.
    previous: Vec2,
    /// The seeker that knocked it out of the player's hands, which it does not
    /// hurt until they have parted.
    swatted_by: Option<u32>,
    swat_timer: f32,
    hard_hit_timer: f32,
    teaches: bool,
    tutorial_timer: f32,
}

impl Theo {
    /// Strength of the light and bloom that the crystal bursts in.
    pub(crate) fn burst_glow(&self) -> Option<f32> {
        // It follows `progress` for a second, and stays as that left it: a tick
        // short of full.
        const LAST: f32 = 0.983_336;
        self.shatter.map(|shatter| match shatter {
            // The step counts `progress` on, after the glow has followed it.
            Shatter::Floating { progress } => (progress - DELTA).clamp(0.0, LAST),
            _ => LAST,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GliderPose {
    Idle,
    Held,
    /// Opening, and then open: `fall`, then `fallLoop`.
    Open,
    Death,
}

#[derive(Clone, Debug)]
pub struct Glider {
    /// Whether it floats on its platform of bubbles, which goes away once the
    /// player takes it.
    pub bubble: bool,
    pub pose: GliderPose,
    /// Seconds since the pose began.
    pub pose_time: f32,
    /// Radians.
    pub rotation: f32,
    pub scale: Vec2,
    /// Destroyed by a barrier. It is still drawn, without its outline.
    pub destroyed: bool,
    /// What the destruction still waits for. `None` before its first tick.
    death_timer: Option<f32>,
    start: Vec2,
    bob: f32,
    low_friction_timer: f32,
    teaches: bool,
    tutorial_open: bool,
    whistling: bool,
}

#[derive(Clone, Debug)]
pub enum Kind {
    Theo(Theo),
    Glider(Glider),
}

/// A thing that can be carried.
#[derive(Clone, Debug)]
pub struct Holdable {
    pub id: HoldableId,
    pub kind: Kind,
    pub speed: Vec2,
    /// Its place among what is drawn: higher is further back. The player is at
    /// 0.
    pub depth: i32,
    body: Body,
    held: bool,
    /// Seconds until gravity works on it again.
    float_timer: f32,
    /// Seconds until the player can pick it up again.
    rest_timer: f32,
    no_gravity_timer: f32,
    /// The lift speed of the last tick, which throws it when the platform under
    /// it stops.
    last_lift: Vec2,
    removed: bool,
    /// It has left the room, but still counts until its next turn.
    leaves: bool,
}

/// What a tick passes around.
struct Tick<'a> {
    scene: Scene<'a>,
    world: &'a mut World,
    machinery: &'a mut dyn Machinery,
    room: Rect,
    barriers: &'a [Rect],
    effects: &'a mut Effects,
}

impl Holdable {
    fn new(id: HoldableId, position: Vec2, kind: Kind) -> Holdable {
        let (depth, lift_grace) = match kind {
            Kind::Theo(_) => (THEO_DEPTH, 0.1),
            Kind::Glider(_) => (GLIDER_DEPTH, 0.16),
        };
        Holdable {
            id,
            kind,
            speed: Vec2::ZERO,
            depth,
            body: Body::new(position, lift_grace),
            held: false,
            float_timer: 0.0,
            rest_timer: 0.0,
            no_gravity_timer: 0.0,
            last_lift: Vec2::ZERO,
            removed: false,
            leaves: false,
        }
    }

    pub fn position(&self) -> Vec2 {
        self.body.position
    }

    pub fn center(&self) -> Vec2 {
        self.body.center()
    }

    pub fn is_held(&self) -> bool {
        self.held
    }

    /// Whether carrying it slows down running. Otherwise it slows falling.
    pub fn is_heavy(&self) -> bool {
        matches!(self.kind, Kind::Theo(_))
    }

    /// Whether to show the lesson about grabbing, 24 pixels above it. The lines
    /// are `tutorial_carry` and `tutorial_hold`.
    pub fn shows_tutorial(&self) -> bool {
        match &self.kind {
            Kind::Theo(theo) => theo.tutorial_timer > TUTORIAL_WAIT,
            Kind::Glider(glider) => glider.tutorial_open,
        }
    }

    /// Where the player must be to pick it up.
    fn pickup_area(&self) -> Area {
        let half = if self.is_heavy() { 8.0 } else { 10.0 };
        Area::around(self.body.position, -half, -16.0, half * 2.0, 22.0)
    }

    fn is_touchable(&self) -> bool {
        !matches!(&self.kind, Kind::Glider(glider) if glider.destroyed)
    }

    fn tick_timers(&mut self, delta: f32) {
        for timer in [&mut self.rest_timer, &mut self.float_timer] {
            if *timer > 0.0 {
                *timer -= delta;
            }
        }
        self.body.tick(delta);
    }

    fn picked_up(&mut self, effects: &mut Effects) {
        self.depth = HELD_DEPTH;
        self.held = true;
        self.speed = Vec2::ZERO;
        let Kind::Glider(glider) = &mut self.kind else {
            return;
        };
        if glider.bubble {
            for index in 0..BUBBLE_POINTS {
                let kind = ParticleKind::GliderPlatform {
                    alpha: bubble_alpha(index),
                };
                effects.particles(kind, 1, self.body.position, Vec2::ZERO);
            }
        }
        self.body.pushable = false;
        glider.low_friction_timer = GLIDER_LOW_FRICTION_TIME;
        glider.bubble = false;
        glider.teaches = false;
    }

    fn released(&mut self, world: &World, mut force: Vec2, effects: &mut Effects) {
        let stuck = |at| Body::solid_at(world, at, None).is_some();
        if stuck(self.body.position) {
            // Look for room in the direction of the throw, and below it.
            if force.x != 0.0 {
                let side = sign(force.x);
                let free =
                    (1..=RELEASE_REACH).find(|step| !stuck(self.body.offset(side * step, 0)));
                if let Some(step) = free {
                    self.body.position = self.body.offset(side * step, 0);
                }
            }
            while stuck(self.body.position) {
                self.body.position = self.body.offset(0, 1);
            }
        }
        self.held = false;
        self.float_timer = RELEASE_FLOAT_TIME;
        match &self.kind {
            Kind::Theo(theo) => {
                // A crystal lost in the player's hands kills them, and only
                // then do they let go. It keeps bursting in front of all else.
                if theo.dying.is_none() {
                    self.depth = THEO_DEPTH;
                }
                self.rest_timer = 0.1;
                if force.x != 0.0 && force.y == 0.0 {
                    force.y = -0.4;
                }
                self.speed = force * THEO_THROW;
                if self.speed != Vec2::ZERO {
                    self.no_gravity_timer = 0.1;
                }
            }
            Kind::Glider(_) => {
                self.depth = GLIDER_DEPTH;
                self.rest_timer = 0.3;
                if force.x == 0.0 {
                    let event = "event:/new_content/char/madeline/glider_drop";
                    effects.sound(event, self.body.position);
                }
                self.body.pushable = true;
                force.y *= 0.5;
                if force.x != 0.0 && force.y == 0.0 {
                    force.y = -0.4;
                }
                self.speed = force * GLIDER_THROW;
            }
        }
    }

    /// Falls out of the player's hands by itself.
    fn slip(&mut self, world: &World, force: Vec2, effects: &mut Effects) {
        self.released(world, force, effects);
        effects.push(Effect::LetGo(self.id));
    }

    /// Slides to a stop, or off a ledge, or jumps when what it stands on stops.
    fn stand(&mut self, world: &World, delta: f32) {
        let speed = &mut self.speed;
        let target = if !self.body.is_grounded(world, 3, 1) {
            LEDGE_SPEED
        } else if !self.body.is_grounded(world, -3, 1) {
            -LEDGE_SPEED
        } else {
            0.0
        };
        speed.x = approach(speed.x, target, GROUND_FRICTION * delta);
        let lift = self.body.lift_speed();
        if lift == Vec2::ZERO && self.last_lift != Vec2::ZERO {
            *speed = self.last_lift;
            self.last_lift = Vec2::ZERO;
            speed.y = (speed.y * LIFT_JUMP_MULT).min(0.0);
            if speed.x != 0.0 && speed.y == 0.0 {
                speed.y = LIFT_HOP;
            }
            if speed.y < 0.0 {
                self.no_gravity_timer = LIFT_FLOAT_TIME;
            }
        } else {
            self.last_lift = lift;
            if lift.y < 0.0 && speed.y < 0.0 {
                speed.y = 0.0;
            }
        }
    }

    fn fall(&mut self, friction: f32, target: f32, gravity: f32, delta: f32) {
        self.speed.x = approach(self.speed.x, 0.0, friction * delta);
        if self.no_gravity_timer > 0.0 {
            self.no_gravity_timer -= delta;
        } else {
            self.speed.y = approach(self.speed.y, target, gravity * delta);
        }
    }

    fn update(&mut self, tick: &mut Tick) {
        if self.leaves {
            self.removed = true;
            return;
        }
        match self.kind {
            Kind::Theo(_) => self.update_theo(tick),
            Kind::Glider(_) => self.update_glider(tick),
        }
    }

    // Theo

    fn theo(&mut self) -> &mut Theo {
        match &mut self.kind {
            Kind::Theo(theo) => theo,
            Kind::Glider(_) => unreachable!("only called for a crystal"),
        }
    }

    fn update_theo(&mut self, tick: &mut Tick) {
        let delta = tick.scene.delta;
        self.step_shatter(delta, tick.effects);
        self.tick_timers(delta);
        if let Some(progress) = &mut self.theo().dying {
            let step = f64::from(delta) / f64::from(THEO_DEATH_TIME);
            *progress = approach(*progress, 1.0, step as f32);
            return;
        }
        let theo = self.theo();
        if theo.shatter.is_some() {
            return;
        }
        if theo.swat_timer > 0.0 {
            theo.swat_timer -= delta;
        }
        theo.hard_hit_timer -= delta;
        if theo.on_pedestal {
            self.depth = PEDESTAL_DEPTH + 1;
            return;
        }
        self.depth = THEO_DEPTH;
        if self.held {
            self.last_lift = Vec2::ZERO;
        } else {
            self.move_theo(tick);
        }
        if self.theo().dying.is_none() {
            self.check_touchables(tick);
        }
        self.forget_swat(tick);

        let shows = !self.held && tick.scene.found_theo && self.body.on_ground(tick.world);
        let theo = self.theo();
        if theo.teaches {
            theo.tutorial_timer = if shows && !theo.on_pedestal {
                theo.tutorial_timer + delta
            } else {
                0.0
            };
        }
    }

    fn move_theo(&mut self, tick: &mut Tick) {
        let delta = tick.scene.delta;
        if self.body.on_ground(tick.world) {
            self.stand(tick.world, delta);
        } else if self.float_timer <= 0.0 {
            let is_slow = self.speed.y.abs() <= THEO_APEX;
            let gravity = THEO_GRAVITY * if is_slow { 0.5 } else { 1.0 };
            let friction = THEO_AIR_FRICTION * if self.speed.y < 0.0 { 0.5 } else { 1.0 };
            self.fall(friction, THEO_MAX_FALL, gravity, delta);
        }
        self.theo().previous = self.body.exact();
        if let Some(hit) = self.body.move_h(tick.world, self.speed.x * delta) {
            self.theo_hit_side(hit, tick);
        }
        if let Some(hit) = self.body.move_v(tick.world, self.speed.y * delta) {
            self.theo_hit_floor(hit, tick);
        }

        let room = Area::from(tick.room);
        let area = self.body.area();
        let nudge = THEO_NUDGE * delta;
        if self.body.position.x > room.right {
            self.body.move_h(tick.world, nudge);
            if self.body.area().left - 8.0 > room.right {
                self.leaves = true;
            }
        } else if area.left < room.left {
            self.body.position.x = room.left + 4.0;
            self.speed.x *= THEO_BOUNCE_X;
        } else if area.top < room.top - 4.0 {
            // This leaves it below where the check begins. The original does so.
            self.body.position.y = room.top + 4.0 + Body::HEIGHT as f32;
            self.speed.y = 0.0;
        } else if area.bottom > room.bottom && tick.scene.invincible {
            self.body.position.y = room.bottom;
            self.speed.y = SCREEN_BOTTOM_BOUNCE;
            let event = "event:/game/general/assist_screenbottom";
            tick.effects.sound(event, self.body.position);
        } else if area.top > room.bottom {
            self.lose_theo(tick.scene.player, tick.effects);
        }
        if self.body.position.x < room.left + 10.0 {
            self.body.move_h(tick.world, nudge);
        }
        self.leave_gate(tick);
    }

    /// A gate that closed on the crystal lets it slide out to the player.
    fn leave_gate(&mut self, tick: &mut Tick) {
        let Some(player) = tick.scene.player else {
            return;
        };
        let area = self.body.area();
        let gate = tick.world.platforms().iter().find(|platform| {
            platform.collidable
                && area.overlaps(platform.rect.into())
                && tick.machinery.kind(platform.id) == SolidKind::TempleGate
        });
        let Some(id) = gate.map(|gate| gate.id) else {
            return;
        };
        let player_x = player.hitbox.x as f32 + player.hitbox.width as f32 / 2.0;
        let side = sign(player_x - self.body.position.x) as f32;
        set_collidable(tick.world, id, false);
        self.body.move_h(tick.world, side * THEO_NUDGE * tick.scene.delta);
        set_collidable(tick.world, id, true);
    }

    fn theo_hit_side(&mut self, hit: Hit, tick: &mut Tick) {
        press(hit, vec2(sign(self.speed.x) as f32, 0.0), tick);
        tick.effects.sound(THEO_HIT_SIDE, self.body.position);
        if self.speed.x.abs() > 100.0 {
            self.theo_impact(hit.direction, tick.effects);
        }
        self.speed.x *= THEO_BOUNCE_X;
    }

    fn theo_hit_floor(&mut self, hit: Hit, tick: &mut Tick) {
        let kind = press(hit, vec2(0.0, sign(self.speed.y) as f32), tick);
        if self.speed.y > 0.0 {
            let mut hardness = 0.0;
            if self.theo().hard_hit_timer <= 0.0 {
                hardness = clamped_map(self.speed.y, (0.0, 200.0), (0.0, 1.0));
                self.theo().hard_hit_timer = THEO_HARD_HIT_GAP;
            }
            tick.effects.push(Effect::Sound {
                event: THEO_HIT_GROUND,
                position: self.body.position,
                parameters: vec![("crystal_velocity", hardness)],
            });
        }
        if self.speed.y > 160.0 {
            self.theo_impact(hit.direction, tick.effects);
        }
        let deadens = matches!(kind, SolidKind::SwapBlock | SolidKind::DashSwitch);
        if self.speed.y > THEO_BOUNCE_MIN && !deadens {
            self.speed.y *= THEO_BOUNCE_Y;
        } else {
            self.speed.y = 0.0;
        }
    }

    fn theo_impact(&self, direction: Vec2, effects: &mut Effects) {
        use std::f32::consts::{FRAC_PI_2, PI};
        let (at, area) = (self.body.position, self.body.area());
        let (angle, position, range) = if direction.x > 0.0 {
            (PI, vec2(area.right, at.y - 4.0), vec2(0.0, 6.0))
        } else if direction.x < 0.0 {
            (0.0, vec2(area.left, at.y - 4.0), vec2(0.0, 6.0))
        } else if direction.y > 0.0 {
            (-FRAC_PI_2, vec2(at.x, area.bottom), vec2(6.0, 0.0))
        } else {
            (FRAC_PI_2, vec2(at.x, area.top), vec2(6.0, 0.0))
        };
        effects.push(Effect::Particles {
            kind: ParticleKind::TheoImpact,
            count: 12,
            position,
            range,
            angle: Some(angle),
        });
    }

    /// Breaks the crystal, which the player does not survive.
    fn lose_theo(&mut self, player: Option<Carrier>, effects: &mut Effects) {
        if self.theo().dying.is_some() {
            return;
        }
        self.theo().dying = Some(0.0);
        if let Some(player) = player {
            effects.push(Effect::KillPlayer {
                direction: vec2(-player.facing.sign() as f32, 0.0),
            });
        }
        effects.sound("event:/char/madeline/death", self.body.position);
        self.depth = DYING_DEPTH;
        self.body.pushable = false;
    }

    fn hit_spinner(&mut self, world: &World, spinner: Vec2) {
        let rests = |vector: Vec2| vector.length() < THEO_REST;
        let Kind::Theo(theo) = &self.kind else {
            return;
        };
        if !self.held
            && rests(self.speed)
            && rests(self.body.lift_speed())
            && rests(minus(theo.previous, self.body.exact()))
            && self.body.on_ground(world)
        {
            let side = if self.body.position.x < spinner.x {
                -1.0
            } else {
                1.0
            };
            self.speed = vec2(side * THEO_KNOCK, -30.0);
        }
    }

    /// Once the seeker that knocked the crystal away has let go of it, it can
    /// be hurt again.
    fn forget_swat(&mut self, tick: &Tick) {
        let area = self.body.area();
        let theo = self.theo();
        let touches = tick.scene.touchables.iter().any(|touchable| {
            matches!(touchable, Touchable::Seeker { id, attack, .. }
                if Some(*id) == theo.swatted_by && area.overlaps((*attack).into()))
        });
        if theo.swat_timer <= 0.0 && !touches {
            theo.swatted_by = None;
        }
    }

    fn step_shatter(&mut self, delta: f32, effects: &mut Effects) {
        let speed = self.speed;
        let theo = self.theo();
        if let Some(time) = &mut theo.broken_for {
            *time += delta;
        }
        let Some(shatter) = theo.shatter else {
            return;
        };
        let mut position = self.body.position;
        let next = match shatter {
            Shatter::Floating { progress } if progress < 1.0 => {
                position += speed * (1.0 - progress) * delta;
                Shatter::Floating {
                    progress: progress + delta,
                }
            }
            Shatter::Floating { .. } => Shatter::Waiting { left: 0.5 },
            Shatter::Waiting { left } if left > 0.0 => Shatter::Waiting { left: left - delta },
            Shatter::Waiting { .. } => {
                effects.push(Effect::Shake);
                self.theo().broken_for = Some(0.0);
                Shatter::Burst { left: 1.0 }
            }
            Shatter::Burst { left } if left > 0.0 => Shatter::Burst { left: left - delta },
            Shatter::Burst { .. } => {
                effects.push(Effect::Shake);
                Shatter::Done
            }
            Shatter::Done => Shatter::Done,
        };
        self.body.position = position;
        self.theo().shatter = Some(next);
    }

    // Gliders

    fn glider(&mut self) -> &mut Glider {
        match &mut self.kind {
            Kind::Glider(glider) => glider,
            Kind::Theo(_) => unreachable!("only called for a glider"),
        }
    }

    fn update_glider(&mut self, tick: &mut Tick) {
        let delta = tick.scene.delta;
        let holder = tick.scene.player.filter(|_| self.held);
        if calc::scene_interval(tick.scene.time, delta, 0.05) {
            let position = self.body.center() + vec2(0.0, -9.0);
            let kind = ParticleKind::GliderGlow;
            tick.effects.particles(kind, 1, position, vec2(10.0, 4.0));
        }
        let in_air = holder.filter(|holder| !holder.on_ground(tick.world));
        self.lean(holder, in_air.is_some(), delta);
        self.whistle(in_air, tick.effects);
        self.tick_timers(delta);
        self.glider().tick(delta);
        if self.glider().destroyed {
            self.vanish(delta, tick.effects);
            self.body.position += self.speed * delta;
            return;
        }

        let area = self.body.area();
        if tick.barriers.iter().any(|it| area.overlaps((*it).into())) {
            self.glider().destroyed = true;
            if self.held {
                self.slip(tick.world, Vec2::ZERO, tick.effects);
                let speed = holder.map_or(Vec2::ZERO, |holder| holder.speed);
                self.speed = speed * 0.333;
                tick.effects.push(Effect::Rumble(Rumble::Medium));
            }
            return;
        }
        if self.held {
            self.last_lift = Vec2::ZERO;
        } else if self.glider().bubble {
            let glider = self.glider();
            let bob = f64::from(glider.bob).sin() as f32;
            self.body.position = glider.start + vec2(0.0, bob);
        } else {
            self.move_glider(tick);
            if self.removed {
                return;
            }
            self.check_touchables(tick);
        }
        self.pose_glider(holder, tick);

        let grounded = self.body.is_grounded(tick.world, 0, 4);
        let held = self.held;
        let glider = self.glider();
        glider.tutorial_open = glider.teaches && !held && (grounded || glider.bubble);
    }

    /// Leans against the way the player flies.
    fn lean(&mut self, holder: Option<Carrier>, in_air: bool, delta: f32) {
        // Radians, as the original has them: 60 degrees in the air, 40 on the
        // ground.
        let most = if in_air {
            std::f32::consts::PI / 3.0
        } else {
            0.698_131_7
        };
        let target = holder.map_or(0.0, |holder| {
            clamped_map(holder.speed.x, (-300.0, 300.0), (most, -most))
        });
        let glider = self.glider();
        glider.rotation = approach(glider.rotation, target, std::f32::consts::PI * delta);
    }

    /// Sounds the wind while the player hangs from it.
    fn whistle(&mut self, in_air: Option<Carrier>, effects: &mut Effects) {
        let (id, position) = (self.id, self.body.position);
        let glider = self.glider();
        let Some(holder) = in_air.filter(|_| glider.pose == GliderPose::Open) else {
            self.hush(effects);
            return;
        };
        if !glider.whistling {
            glider.whistling = true;
            effects.sound(
                "event:/new_content/game/10_farewell/glider_engage",
                position,
            );
            effects.push(Effect::LoopStarted {
                by: id,
                event: GLIDER_LOOP,
            });
        }
        let rise = if holder.speed.y < 0.0 { 2.0 } else { 1.0 };
        let speed = vec2(holder.speed.x * 0.5, holder.speed.y * rise).length();
        effects.push(Effect::LoopSet {
            by: id,
            parameter: "glider_speed",
            value: (f64::from(speed) / 120.0 * f64::from(0.7f32)) as f32,
        });
    }

    fn hush(&mut self, effects: &mut Effects) {
        let id = self.id;
        if std::mem::take(&mut self.glider().whistling) {
            effects.push(Effect::LoopStopped { by: id });
        }
    }

    fn vanish(&mut self, delta: f32, effects: &mut Effects) {
        let position = self.body.position;
        let glider = self.glider();
        match &mut glider.death_timer {
            None => {
                glider.death_timer = Some(GLIDER_DEATH_TIME);
                glider.show(GliderPose::Death);
                let event = "event:/new_content/game/10_farewell/glider_emancipate";
                effects.sound(event, position);
            }
            Some(left) if *left > 0.0 => *left -= delta,
            Some(_) => self.removed = true,
        }
    }

    fn move_glider(&mut self, tick: &mut Tick) {
        let delta = tick.scene.delta;
        let glider = self.glider();
        if glider.low_friction_timer > 0.0 {
            glider.low_friction_timer -= delta;
        }
        let friction = if self.speed.y >= 0.0 && self.glider().low_friction_timer > 0.0 {
            GLIDER_LOW_FRICTION
        } else {
            GLIDER_FRICTION
        };
        if self.body.on_ground(tick.world) {
            self.stand(tick.world, delta);
        } else if self.float_timer <= 0.0 {
            let gravity = GLIDER_GRAVITY * if self.speed.y >= -30.0 { 0.5 } else { 1.0 };
            // An updraft holds it up.
            let target = if tick.scene.wind.y < 0.0 {
                0.0
            } else {
                GLIDER_MAX_FALL
            };
            self.fall(friction, target, gravity, delta);
        }
        if let Some(hit) = self.body.move_h(tick.world, self.speed.x * delta) {
            press(hit, vec2(sign(self.speed.x) as f32, 0.0), tick);
            self.glider_hit_side(tick.effects);
        }
        if self.body.move_v(tick.world, self.speed.y * delta).is_some() {
            self.glider_hit_floor(tick.effects);
        }

        let room = Area::from(tick.room);
        let area = self.body.area();
        if area.left < room.left {
            self.body.position.x = room.left + 4.0;
            self.glider_hit_side(tick.effects);
        } else if area.right > room.right {
            self.body.position.x = room.right - 4.0;
            self.glider_hit_side(tick.effects);
        }
        if area.top < room.top {
            self.body.position.y = room.top + Body::HEIGHT as f32;
            self.glider_hit_floor(tick.effects);
        } else if area.top > room.bottom + GLIDER_FALL_MARGIN as f32 {
            self.removed = true;
        }
    }

    fn glider_hit_side(&mut self, effects: &mut Effects) {
        let event = if self.speed.x < 0.0 {
            "event:/new_content/game/10_farewell/glider_wallbounce_left"
        } else {
            "event:/new_content/game/10_farewell/glider_wallbounce_right"
        };
        effects.sound(event, self.body.position);
        self.speed.x *= -1.0;
        self.glider().scale = vec2(0.8, 1.2);
    }

    fn glider_hit_floor(&mut self, effects: &mut Effects) {
        if self.speed.y.abs() > 8.0 {
            self.glider().scale = vec2(1.2, 0.8);
            let event = "event:/new_content/game/10_farewell/glider_land";
            effects.sound(event, self.body.position);
        }
        self.speed.y = if self.speed.y < 0.0 {
            self.speed.y * -0.5
        } else {
            0.0
        };
    }

    fn pose_glider(&mut self, holder: Option<Carrier>, tick: &mut Tick) {
        let delta = tick.scene.delta;
        let updraft = tick.scene.wind.y < 0.0;
        let mut target = vec2(1.0, 1.0);
        match holder {
            None if updraft => self.open(tick.effects),
            None => self.glider().show(GliderPose::Idle),
            Some(holder) if holder.speed.y > 20.0 || updraft => {
                if calc::scene_interval(tick.scene.time, delta, 0.04) {
                    let (kind, height) = if updraft {
                        (ParticleKind::GliderGlideUp, 20.0)
                    } else {
                        (ParticleKind::GliderGlide, 10.0)
                    };
                    let position = self.body.position + vec2(0.0, -height);
                    tick.effects.particles(kind, 1, position, vec2(6.0, 4.0));
                }
                self.open(tick.effects);
                target = match holder.steer_y {
                    1.. => vec2(0.7, 1.4),
                    0 => target,
                    _ => vec2(1.2, 0.8),
                };
                tick.effects.push(Effect::Rumble(Rumble::Climb));
            }
            Some(_) => self.glider().show(GliderPose::Held),
        }
        let scale = &mut self.glider().scale;
        scale.x = approach(scale.x, target.x, delta * 2.0);
        scale.y = approach(scale.y, target.y, delta * 2.0);
    }

    fn open(&mut self, effects: &mut Effects) {
        let (center, held) = (self.body.center(), self.held);
        let glider = self.glider();
        if glider.pose == GliderPose::Open {
            return;
        }
        glider.show(GliderPose::Open);
        glider.scale = vec2(1.5, 0.6);
        let (sin, cos) = glider.rotation.sin_cos();
        effects.push(Effect::Particles {
            kind: ParticleKind::GliderExpand,
            count: 16,
            position: center + vec2(12.0 * sin, -12.0 * cos),
            range: vec2(8.0, 3.0),
            angle: Some(glider.rotation - std::f32::consts::FRAC_PI_2),
        });
        if held {
            effects.push(Effect::Rumble(Rumble::Short));
        }
    }

    // What both do

    fn check_touchables(&mut self, tick: &mut Tick) {
        for (index, touchable) in tick.scene.touchables.iter().enumerate() {
            let area = self.body.area();
            match *touchable {
                Touchable::Spring { rect, direction } => {
                    if area.overlaps(rect.into()) && self.hit_spring(tick.world, rect, direction) {
                        let x = rect.x as f32 + rect.width as f32 / 2.0;
                        let position = vec2(x, rect.bottom() as f32);
                        tick.effects.sound("event:/game/general/spring", position);
                        tick.effects.push(Effect::SpringBounced { index });
                    }
                }
                Touchable::Spinner { position } => {
                    let bar = Area::around(position, -8.0, -3.0, 16.0, 4.0);
                    if area.overlaps_circle(position, 6.0) || area.overlaps(bar) {
                        self.hit_spinner(tick.world, position);
                    }
                }
                Touchable::Eyeball { rect } => {
                    if area.overlaps(rect.into())
                        && self.is_heavy()
                        && !self.held
                        && self.speed.x > 32.0
                    {
                        self.speed = vec2(-50.0, -10.0);
                        tick.effects.push(Effect::EyeballBroken { index });
                    }
                }
                Touchable::Seeker { attack, .. } => {
                    if area.overlaps(attack.into()) {
                        self.hit_seeker(index, *touchable, tick);
                    }
                }
                Touchable::Sensor { rect } => {
                    if area.overlaps(rect.into()) {
                        tick.effects.push(Effect::Touched {
                            index,
                            by: self.id,
                            speed: self.speed,
                            dangerous: self.is_dangerous(),
                        });
                    }
                }
            }
        }
    }

    fn is_dangerous(&self) -> bool {
        self.is_heavy() && !self.held && self.speed != Vec2::ZERO
    }

    fn hit_spring(&mut self, world: &World, spring: Rect, direction: Direction) -> bool {
        if self.held {
            return false;
        }
        let side = match direction {
            Direction::Up if self.speed.y >= 0.0 => {
                self.speed.x *= 0.5;
                self.speed.y = SPRING_UP;
                self.no_gravity_timer = 0.15;
                return true;
            }
            Direction::Right if self.speed.x <= 0.0 => 1.0,
            Direction::Left if self.speed.x >= 0.0 => -1.0,
            _ => return false,
        };
        let middle = spring.y as f32 + spring.height as f32 / 2.0;
        self.body.move_towards_y(world, middle + 5.0, 4.0);
        let speed = if self.is_heavy() {
            THEO_SPRING_SIDE
        } else {
            GLIDER_SPRING_SIDE
        };
        self.speed = vec2(side * speed, SPRING_SIDE_UP);
        self.no_gravity_timer = 0.1;
        true
    }

    fn hit_seeker(&mut self, index: usize, seeker: Touchable, tick: &mut Tick) {
        let Touchable::Seeker {
            id,
            center,
            speed_x,
            vulnerable,
            charging,
            ..
        } = seeker
        else {
            return;
        };
        let spared = matches!(&self.kind, Kind::Theo(theo) if theo.swatted_by == Some(id));
        if vulnerable && self.is_dangerous() && !spared {
            self.speed = away(center, self.body.center(), THEO_KNOCK);
            tick.effects.sound(THEO_HIT_SIDE, self.body.position);
        } else if charging && self.held {
            if let Kind::Theo(theo) = &mut self.kind
                && theo.swatted_by.is_none()
            {
                theo.swat_timer = SWAT_TIME;
                theo.swatted_by = Some(id);
                let force = vec2(SWAT_FORCE.x * sign(speed_x) as f32, SWAT_FORCE.y);
                self.slip(tick.world, force, tick.effects);
            }
        } else {
            return;
        }
        tick.effects.push(Effect::SeekerHit {
            index,
            speed: away(self.body.center(), center, THEO_KNOCK),
        });
    }

    /// Gets out of a solid that crushed it, or is lost.
    fn crushed(&mut self, world: &World, target: Vec2, scene: &Scene, effects: &mut Effects) {
        if self.body.squeeze_out(world, target) {
            return;
        }
        match self.kind {
            Kind::Theo(_) if scene.invincible => {}
            Kind::Theo(_) => self.lose_theo(scene.player, effects),
            Kind::Glider(_) => {
                self.hush(effects);
                self.removed = true;
            }
        }
    }

    /// Whether it would be carried by a platform that is at `rect`.
    pub(crate) fn is_riding(&self, platform: &Platform, rect: Rect) -> bool {
        let below = Body::area_at(self.body.offset(0, 1)).overlaps_platform(platform, rect);
        match platform.kind {
            // A solid does not carry a crystal that is rising or falling.
            PlatformKind::Solid => below && !(self.is_heavy() && self.speed.y != 0.0),
            PlatformKind::OneWay => below && !self.body.area().overlaps_platform(platform, rect),
        }
    }
}

impl Glider {
    fn tick(&mut self, delta: f32) {
        use std::f32::consts::PI;
        self.pose_time += delta;
        // The original wraps the angle after four turns.
        let step = f64::from(PI * 2.0) * f64::from(GLIDER_BOB_FREQUENCY) * f64::from(delta);
        let angle = (f64::from(self.bob) + step) as f32;
        let turns = f64::from(PI * 8.0);
        self.bob = ((f64::from(angle) + turns) % turns) as f32;
    }

    fn show(&mut self, pose: GliderPose) {
        if self.pose != pose {
            self.pose = pose;
            self.pose_time = 0.0;
        }
    }
}

impl Holdable {
    /// The pixels of a glider's platform of bubbles and how opaque each is, or
    /// nothing if it has none. `time` is [`Scene::time`].
    pub fn bubble_points(&self, time: f32) -> impl Iterator<Item = (Vec2, f32)> + '_ {
        let shown = matches!(&self.kind, Kind::Glider(glider) if glider.bubble);
        let count = if shown { BUBBLE_POINTS } else { 0 };
        (0..count).map(move |index| {
            let angle = f64::from(time) + index as f64 * f64::from(0.2f32);
            let y = (angle.sin() * 1.799_999_952_316_284_2).round_ties_even();
            let offset = vec2(index as f32 - 12.0, y as f32 - 5.0);
            (self.body.position + offset, bubble_alpha(index))
        })
    }
}

fn bubble_alpha(index: usize) -> f32 {
    if index <= 1 || index >= BUBBLE_POINTS - 2 {
        0.4
    } else {
        0.8
    }
}

impl Carrier {
    /// Whether they stand on something right now, which can differ from what
    /// they noted at the start of their update.
    fn on_ground(&self, world: &World) -> bool {
        world.ground_below(self.hitbox, 1, true).is_some()
    }
}

/// Presses the dash switch that was hit, if it was one, and says what it was.
fn press(hit: Hit, direction: Vec2, tick: &mut Tick) -> SolidKind {
    let Surface::Platform(id) = hit.surface else {
        return SolidKind::Plain;
    };
    let kind = tick.machinery.kind(id);
    if kind == SolidKind::DashSwitch {
        let direction = (direction.x as i32, direction.y as i32);
        tick.machinery.press(tick.world, id, direction);
    }
    kind
}

fn set_collidable(world: &mut World, id: PlatformId, collidable: bool) {
    if let Some(platform) = world.platform_mut(id) {
        platform.collidable = collidable;
    }
}

/// What holds the crystal until the player has dashed into it.
#[derive(Clone, Debug)]
pub struct Pedestal {
    pub position: Vec2,
    platform: PlatformId,
    dropped: bool,
}

/// What comes along when the player leaves for another room.
#[derive(Clone, Debug, Default)]
pub struct Luggage {
    held: Option<Holdable>,
    next: u32,
}

/// One room's things.
#[derive(Clone, Debug)]
pub struct Holdables {
    things: Vec<Holdable>,
    pedestal: Option<Pedestal>,
    /// Areas that destroy gliders. The original's never move.
    barriers: Vec<Rect>,
    room: Rect,
    next: u32,
    /// What is left to update this tick. The original sorts once, when a tick
    /// starts, so a thing that changes hands keeps its turn until the next.
    rest: Vec<Turn>,
    effects: Effects,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turn {
    Thing(HoldableId),
    Pedestal,
}

impl Holdables {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        tour.all("held", self.things.iter_mut().map(|thing| &mut thing.body.position));
    }

    /// Loads `room` and adds its pedestal to `world`, where nothing touches it
    /// yet. `found_theo` is the session's `foundTheoInCrystal` flag. `luggage`
    /// comes from [`Holdables::into_luggage`] of the room the player left. Pass
    /// an empty one after a death.
    pub fn load(room: &Room, world: &mut World, found_theo: bool, luggage: Luggage) -> Holdables {
        let bounds = room.bounds;
        // A crystal that comes along takes the place of the room's own.
        let brings_theo = luggage.held.as_ref().is_some_and(Holdable::is_heavy);
        let mut holdables = Holdables {
            things: luggage.held.into_iter().collect(),
            pedestal: None,
            barriers: Vec::new(),
            room: Rect::new(bounds.x, bounds.y, bounds.width, bounds.height),
            next: luggage.next,
            rest: Vec::new(),
            effects: Effects::default(),
        };
        for entity in &room.entities {
            let position = vec2(
                bounds.x as f32 + entity.position.x,
                bounds.y as f32 + entity.position.y,
            );
            let (x, y) = (position.x as i32, position.y as i32);
            match entity.name.as_str() {
                "theoCrystal" if !brings_theo => {
                    holdables.add(position, Kind::Theo(Theo::new(position, room)));
                }
                "glider" => holdables.add(position, Kind::Glider(Glider::new(position, entity))),
                "theoCrystalPedestal" => {
                    let platform = world.add_solid(Rect::new(x - 16, y - 64, 32, 32));
                    set_collidable(world, platform, false);
                    holdables.pedestal = Some(Pedestal {
                        position,
                        platform,
                        dropped: found_theo,
                    });
                }
                "seekerBarrier" => {
                    let area = Rect::new(x, y, entity.width, entity.height);
                    holdables.barriers.push(area);
                }
                _ => {}
            }
        }
        if holdables.pedestal.is_some()
            && !found_theo
            && let Some(theo) = holdables.theo_mut()
        {
            theo.depth = PEDESTAL_DEPTH + 1;
        }
        holdables
    }

    fn add(&mut self, position: Vec2, kind: Kind) {
        let id = HoldableId(self.next);
        self.next += 1;
        self.things.push(Holdable::new(id, position, kind));
    }

    /// What to take along into the next room.
    pub fn into_luggage(self) -> Luggage {
        Luggage {
            held: self.things.into_iter().find(Holdable::is_held),
            next: self.next,
        }
    }

    /// Everything there is, in the order the map lists it.
    pub fn things(&self) -> &[Holdable] {
        &self.things
    }

    /// `None` once the thing is gone. The player must then forget it.
    pub fn get(&self, id: HoldableId) -> Option<&Holdable> {
        self.things.iter().find(|thing| thing.id == id)
    }

    fn get_mut(&mut self, id: HoldableId) -> Option<&mut Holdable> {
        self.things.iter_mut().find(|thing| thing.id == id)
    }

    /// The crystal, which gates and eyes watch. While there is one, a player
    /// with empty hands cannot leave to the right: keep the right edge of their
    /// hitbox a pixel inside the room.
    pub fn theo(&self) -> Option<&Holdable> {
        self.things.iter().find(|thing| thing.is_heavy())
    }

    fn theo_mut(&mut self) -> Option<&mut Holdable> {
        self.things.iter_mut().find(|thing| thing.is_heavy())
    }

    pub fn pedestal(&self) -> Option<&Pedestal> {
        self.pedestal.as_ref()
    }

    #[must_use]
    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects.0)
    }

    // The player's hands

    /// Picks up the first thing within reach of a player with this hitbox.
    pub fn pick_up(&mut self, hitbox: Rect) -> Option<HoldableId> {
        let hitbox = Area::from(hitbox);
        let thing = self.things.iter_mut().find(|thing| {
            thing.is_touchable() && thing.rest_timer <= 0.0 && thing.pickup_area().overlaps(hitbox)
        })?;
        thing.picked_up(&mut self.effects);
        Some(thing.id)
    }

    /// Moves what the player holds to their hands: their position, plus their
    /// carry offset, plus the `CarryYOffset` of the frame they are drawn with.
    pub fn carry(&mut self, id: HoldableId, hands: Vec2) {
        if let Some(thing) = self.get_mut(id) {
            thing.body.position = hands;
        }
    }

    /// Lets go. The original's `force` is the way the player faces for a throw,
    /// and zero for a drop or a death.
    ///
    /// If the player died because a platform crushed them, make that platform
    /// not collidable during this call, as the original does. Otherwise the
    /// thing is moved out of it.
    pub fn release(&mut self, world: &World, id: HoldableId, force: Vec2) {
        if let Some(thing) = self.things.iter_mut().find(|thing| thing.id == id) {
            thing.released(world, force, &mut self.effects);
        }
    }

    // The tick

    /// Runs what comes before the player's update.
    pub fn before_player(
        &mut self,
        world: &mut World,
        machinery: &mut dyn Machinery,
        scene: Scene,
    ) {
        let depth = match scene.player {
            Some(player) if player.dream_dash => DREAM_DASH_DEPTH,
            _ => PLAYER_DEPTH,
        };
        let order = self.order(|_| true);
        let first = order.partition_point(|(turn, _)| *turn > depth);
        let turns = |part: &[(i32, Turn)]| part.iter().map(|(_, turn)| *turn).collect();
        self.rest = turns(&order[first..]);
        let order = turns(&order[..first]);
        self.run(world, machinery, scene, order);
    }

    /// Runs what comes after it. `scene` must show the player as they are now.
    pub fn after_player(&mut self, world: &mut World, machinery: &mut dyn Machinery, scene: Scene) {
        let rest = std::mem::take(&mut self.rest);
        self.run(world, machinery, scene, rest);
    }

    /// Runs what goes on while the player moves to this room. Gliders wait.
    /// Call this before the player moves.
    pub fn during_transition(
        &mut self,
        world: &mut World,
        machinery: &mut dyn Machinery,
        scene: Scene,
    ) {
        let order = self.order(Holdable::is_heavy);
        let order = order.into_iter().map(|(_, turn)| turn).collect();
        self.run(world, machinery, scene, order);
    }

    fn order(&self, include: impl Fn(&Holdable) -> bool) -> Vec<(i32, Turn)> {
        let things = self.things.iter().filter(|thing| include(thing));
        let mut order: Vec<_> = things
            .map(|thing| (thing.depth, Turn::Thing(thing.id)))
            .chain(
                self.pedestal
                    .iter()
                    .map(|_| (PEDESTAL_DEPTH, Turn::Pedestal)),
            )
            .collect();
        order.sort_by_key(|(depth, _)| std::cmp::Reverse(*depth));
        order
    }

    fn run(
        &mut self,
        world: &mut World,
        machinery: &mut dyn Machinery,
        scene: Scene,
        order: Vec<Turn>,
    ) {
        let mut tick = Tick {
            scene,
            world,
            machinery,
            room: self.room,
            barriers: &self.barriers,
            effects: &mut self.effects,
        };
        for turn in order {
            match turn {
                Turn::Thing(id) => {
                    if let Some(thing) = self.things.iter_mut().find(|thing| thing.id == id) {
                        thing.update(&mut tick);
                    }
                }
                Turn::Pedestal => {
                    let theo = self.things.iter_mut().find(|thing| thing.is_heavy());
                    let pedestal = self.pedestal.as_ref().filter(|pedestal| !pedestal.dropped);
                    if let (Some(theo), Some(pedestal)) = (theo, pedestal) {
                        theo.body.position = pedestal.position + vec2(0.0, -32.0);
                        theo.theo().on_pedestal = true;
                    }
                }
            }
        }
        self.things.retain(|thing| !thing.removed);
    }

    // What happens to them

    /// Carries, pushes and crushes things as a platform moves. `world` already
    /// has it at `to`. `from` and `to` are equal when a landing only passes on
    /// its speed.
    pub fn platform_moved(
        &mut self,
        world: &mut World,
        scene: Scene,
        id: PlatformId,
        from: Rect,
        to: Rect,
        lift_speed: Vec2,
    ) {
        let Some(platform) = world.platform(id).filter(|platform| platform.collidable) else {
            return;
        };
        let kind = platform.kind;
        let (x, y) = (to.x - from.x, to.y - from.y);
        // The original moves along one axis and then the other.
        let corner = from.offset(x, 0);
        if x != 0 {
            self.platform_stepped(world, scene, (id, kind), from, corner, lift_speed);
        }
        if y != 0 || x == 0 {
            self.platform_stepped(world, scene, (id, kind), corner, to, lift_speed);
        }
        self.things.retain(|thing| !thing.removed);
    }

    fn platform_stepped(
        &mut self,
        world: &mut World,
        scene: Scene,
        (id, kind): (PlatformId, PlatformKind),
        from: Rect,
        to: Rect,
        lift_speed: Vec2,
    ) {
        let (x, y) = (to.x - from.x, to.y - from.y);
        // Crushed things look for room around the platform as it is halfway.
        let place = |world: &mut World, rect| {
            if let Some(platform) = world.platform_mut(id) {
                platform.rect = rect;
            }
        };
        let end = world.platform(id).map_or(to, |platform| platform.rect);
        place(world, to);
        let platform = world.platform(id).unwrap();
        let (old, new) = (Area::from(from), Area::from(to));
        for thing in self.things.iter_mut().filter(|thing| !thing.removed) {
            let area = thing.body.area();
            let rides = thing.is_riding(platform, from);
            let step = |body: &mut Body, x, y| {
                body.step_h(world, x, Some(id))
                    .or_else(|| body.step_v(world, y, Some(id)))
            };
            match kind {
                PlatformKind::Solid if !thing.body.pushable => continue,
                PlatformKind::Solid if area.overlaps(new) => {
                    // Pushed out in front. A solid that stays where it is pushes up.
                    let push =
                        |by: i32, near: f32, far: f32| by - if by > 0 { near } else { far } as i32;
                    let (push_x, push_y) = if x == 0 {
                        let (near, far) = (area.top - old.bottom, area.bottom - old.top);
                        (0, push(y, near, far))
                    } else {
                        let (near, far) = (area.left - old.right, area.right - old.left);
                        (push(x, near, far), 0)
                    };
                    if let Some(hit) = step(&mut thing.body, push_x, push_y) {
                        thing.crushed(world, hit.target, &scene, &mut self.effects);
                    }
                }
                PlatformKind::OneWay if !rides => {
                    // Only a rising one lifts what it runs into.
                    if y >= 0
                        || !area.overlaps_platform(platform, to)
                        || area.overlaps_platform(platform, from)
                    {
                        continue;
                    }
                    step(&mut thing.body, 0, (new.top - area.bottom) as i32);
                }
                _ if rides => {
                    step(&mut thing.body, x, y);
                    // Sideways, a one-way platform gives no lift.
                    if kind == PlatformKind::OneWay && x != 0 {
                        continue;
                    }
                }
                _ => continue,
            }
            thing.body.set_lift_speed(lift_speed);
        }
        place(world, end);
    }

    /// Blows gliders along by `amount` pixels, the same as for
    /// `Player::wind_move`.
    pub fn wind_move(&mut self, world: &World, amount: Vec2) {
        for thing in &mut self.things {
            if !thing.is_heavy() && !thing.held {
                thing.body.move_h(world, amount.x * 0.5);
                thing.body.move_v(world, amount.y);
            }
        }
    }

    /// Throws the crystal away from an explosion. Call this if it is in range
    /// and no solid lies between them.
    pub fn explode_theo(&mut self, from: Vec2) {
        let Some(index) = self.things.iter().position(Holdable::is_heavy) else {
            return;
        };
        let theo = &mut self.things[index];
        if theo.held {
            return;
        }
        let center = theo.body.center();
        theo.speed = away(from, center, THEO_KNOCK);
        self.effects.push(Effect::Slash {
            position: center,
            angle: theo.speed.y.atan2(theo.speed.x),
        });
    }

    /// Lifts the crystal out of a block that is about to appear around it, by
    /// up to 4 pixels. False means there is no room, and the block must wait.
    /// The block must be solid in `world` during this call.
    pub fn lift_theo_out(&mut self, world: &World) -> bool {
        let Some(theo) = self.theo_mut() else {
            return true;
        };
        let spot = (1..=4)
            .map(|y| theo.body.offset(0, -y))
            .find(|spot| Body::solid_at(world, *spot, None).is_none());
        if let Some(spot) = spot {
            theo.body.position = spot;
        }
        spot.is_some()
    }

    /// Starts the ending in which the crystal floats up and bursts, and takes
    /// the first step of it. Call this after [`Holdables::before_player`] in
    /// the tick that starts it: the eye's script moves the crystal, and the eye
    /// updates after the crystal has flown on for that tick, which is `delta`
    /// seconds long.
    pub fn shatter_theo(&mut self, delta: f32) {
        // Not `theo_mut`, which would borrow the effects as well.
        if let Some(theo) = self.things.iter_mut().find(|thing| thing.is_heavy()) {
            theo.theo().shatter = Some(Shatter::Floating { progress: 0.0 });
            theo.step_shatter(delta, &mut self.effects);
        }
    }

    // The pedestal

    /// Makes the pedestal solid, so that the player can dash into it. The scene
    /// in which they find Theo does this.
    pub fn arm_pedestal(&mut self, world: &mut World) {
        if let Some(pedestal) = &self.pedestal {
            set_collidable(world, pedestal.platform, true);
        }
    }

    /// For the player's `World::dashed_into`. `None` if the solid is not the
    /// pedestal.
    pub fn dashed_into(&mut self, world: &mut World, solid: PlatformId) -> Option<DashCollision> {
        let pedestal = self.pedestal.as_mut().filter(|it| it.platform == solid)?;
        pedestal.dropped = true;
        set_collidable(world, solid, false);
        self.effects.push(Effect::Flash);
        self.effects.push(Effect::Freeze(0.1));
        self.effects.push(Effect::Rumble(Rumble::Short));
        if let Some(theo) = self.things.iter_mut().find(|thing| thing.is_heavy()) {
            theo.theo().on_pedestal = false;
            theo.speed = vec2(0.0, -300.0);
            let event = "event:/game/05_mirror_temple/crystaltheo_break_free";
            self.effects.sound(event, theo.body.position);
        }
        Some(DashCollision::Rebound)
    }

    /// Ends that scene, skipped or not: the crystal rests on the floor.
    pub fn finish_rescue(&mut self, world: &mut World) {
        if let Some(pedestal) = &mut self.pedestal {
            pedestal.dropped = true;
            set_collidable(world, pedestal.platform, false);
        }
        let bottom = self.room.bottom() as f32;
        let Some(theo) = self.theo_mut() else {
            return;
        };
        theo.depth = THEO_DEPTH;
        theo.theo().on_pedestal = false;
        theo.speed = Vec2::ZERO;
        while !theo.body.on_ground(world) && theo.body.position.y < bottom {
            theo.body.move_v(world, 1.0);
        }
    }
}

impl Theo {
    fn new(position: Vec2, room: &Room) -> Theo {
        Theo {
            on_pedestal: false,
            dying: None,
            broken_for: None,
            shatter: None,
            previous: position,
            swatted_by: None,
            swat_timer: 0.0,
            hard_hit_timer: 0.0,
            // The room in which the player finds him.
            teaches: room.name == "e-00",
            tutorial_timer: 0.0,
        }
    }
}

impl Glider {
    fn new(position: Vec2, entity: &maps::Entity) -> Glider {
        let flag = |key| entity.attributes.bool(key).unwrap_or(false);
        Glider {
            bubble: flag("bubble"),
            pose: GliderPose::Idle,
            pose_time: 0.0,
            rotation: 0.0,
            scale: vec2(1.0, 1.0),
            destroyed: false,
            death_timer: None,
            start: position,
            bob: 0.0,
            low_friction_timer: 0.0,
            teaches: flag("tutorial"),
            tutorial_open: flag("tutorial"),
            whistling: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Slow motion must not drop the crystal any faster than it slows the player.
    #[test]
    fn a_crystal_falls_by_the_length_of_the_tick() {
        let fall = |ticks: usize, delta: f32| {
            let theo = Theo {
                on_pedestal: false,
                dying: None,
                broken_for: None,
                shatter: None,
                previous: Vec2::ZERO,
                swatted_by: None,
                swat_timer: 0.0,
                hard_hit_timer: 0.0,
                teaches: false,
                tutorial_timer: 0.0,
            };
            let mut holdables = Holdables {
                things: Vec::new(),
                pedestal: None,
                barriers: Vec::new(),
                room: Rect::new(-100, -100, 400, 4000),
                next: 0,
                rest: Vec::new(),
                effects: Effects::default(),
            };
            holdables.add(Vec2::ZERO, Kind::Theo(theo));
            let mut world = World::default();
            for n in 1..=ticks {
                let scene = Scene {
                    player: None,
                    wind: Vec2::ZERO,
                    time: n as f32 * delta,
                    delta,
                    invincible: false,
                    found_theo: false,
                    touchables: &[],
                };
                holdables.before_player(&mut world, &mut (), scene);
            }
            holdables.theo().unwrap().position().y
        };
        let (full, slow) = (fall(30, DELTA), fall(60, DELTA / 2.0));
        assert!(full > 40.0 && (full - slow).abs() < 3.0, "{full} {slow}");
        assert!(fall(30, DELTA / 2.0) < full / 2.0);
    }
}
