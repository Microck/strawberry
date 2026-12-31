//! Player movement: a fixed 60 Hz port of the `Player`, `Actor` and `Input`
//! logic in Celeste 1.4. The step order matters as much as the constants, so
//! [`Player::update`] keeps the order of the original `Player.Update`.
//!
//! Each tick, the level should:
//!
//! 1. if the speed of the game changes, call [`Player::set_step`] and
//!    [`PlayerInput::set_step`]. Then call [`PlayerInput::update`], even while
//!    the game is frozen;
//! 2. stop here while [`Player::choosing_dash`] returns true, which only the
//!    dash assist makes it do. Then, if a freeze is running, take [`DELTA`]
//!    off it and stop here;
//! 3. call [`Player::update`], then read [`Player::take_events`];
//! 4. test hazards, springs, boosters and feathers against
//!    [`Player::hurtbox`], and call [`Player::die`], [`Player::super_bounce`],
//!    [`Player::boost`] and so on from inside [`Player::touch`], but not in
//!    [`State::CassetteFlight`];
//! 5. enforce the room bounds, except in [`State::DreamDash`], and report a
//!    stop at them with [`Player::hit_bounds_h`] or [`Player::hit_bounds_v`].
//!
//! Objects the player can carry move themselves until [`World::pick_up`] and
//! again from [`World::release`]. In between, [`World::carry`] places them.
//!
//! Wind comes from its own object, which calls [`Player::wind_move`] once a tick.
//!
//! Position, speed, stamina and state match the original's `Player` bit for bit
//! in random rooms with keys or a stick, spikes, room transitions, dream
//! blocks, boosters, feathers, wind, carried objects, wall boosters, summit
//! launches, every assist in [`Assists`], scripted dashes, [`State::Dummy`],
//! cassette flights, Farewell's birds and changes of speed. Of the [`Event`]s,
//! only `Freeze` has been compared.
//!
//! In a cassette's flight a player between pixels can touch the terrain up to a
//! pixel early, because the original drops the fraction for that alone. All it
//! can do there is refill dashes and stamina a tick sooner.
//!
//! Not ported: the other cutscene states, dash and movement bindings that
//! only do one of the two, solids that crush even the invincible, the
//! strawberry seeds' block on ledge hops, and sprite, hair, camera and rumble
//! effects. The assists that are not in [`Assists`] are for the level, which
//! also sets the speed of the game, with [`Player::set_step`].

use crate::motion::Tour;
use crate::geometry::Hitbox;

/// Seconds per tick at full speed. FNA's 60 Hz step is 166,667 ticks of 100 ns.
pub const DELTA: f32 = 0.016_666_7;

const MAX_FALL: f32 = 160.0;
const FAST_MAX_FALL: f32 = 240.0;
const FAST_MAX_ACCEL: f32 = 300.0;
const GRAVITY: f32 = 900.0;
const HALF_GRAVITY_THRESHOLD: f32 = 40.0;
const MAX_RUN: f32 = 90.0;
const RUN_ACCEL: f32 = 1000.0;
const RUN_REDUCE: f32 = 400.0;
const AIR_MULT: f32 = 0.65;
const COLD_MULT: f32 = 0.3;
const SPACE_MULT: f32 = 0.6;
const DUCK_FRICTION: f32 = 500.0;
const DUCK_CORRECT_CHECK: i32 = 4;
const DUCK_CORRECT_SLIDE: f32 = 50.0;

const JUMP_GRACE_TIME: f32 = 0.1;
const JUMP_SPEED: f32 = -105.0;
const JUMP_H_BOOST: f32 = 40.0;
const VAR_JUMP_TIME: f32 = 0.2;
/// A ceiling ends a jump only once this much of it, or less, is left.
const CEILING_VAR_JUMP: f32 = 0.15;
const UPWARD_CORNER_CORRECTION: i32 = 4;
const DASHING_UPWARD_CORNER_CORRECTION: i32 = 5;
const WALL_SPEED_RETENTION_TIME: f32 = 0.06;
const LIFT_X_CAP: f32 = 250.0;
const LIFT_Y_CAP: f32 = -130.0;
const LIFT_GRACE_TIME: f32 = 0.16;
const JUMP_THROUGH_ASSIST_SPEED: f32 = -40.0;

const WALL_JUMP_CHECK: i32 = 3;
const SUPER_WALL_JUMP_CHECK: i32 = 5;
const WALL_JUMP_FORCE_TIME: f32 = 0.16;
const GLIDER_WALL_JUMP_FORCE_TIME: f32 = 0.26;
const WALL_JUMP_H_SPEED: f32 = 130.0;
const WALL_SLIDE_START_MAX: f32 = 20.0;
const WALL_SLIDE_TIME: f32 = 1.2;

const BOUNCE_AUTO_JUMP_TIME: f32 = 0.1;
const BOUNCE_SPEED: f32 = -140.0;
const SUPER_BOUNCE_SPEED: f32 = -185.0;
const SIDE_BOUNCE_SPEED: f32 = 240.0;
const SIDE_BOUNCE_FORCE_TIME: f32 = 0.3;
const REBOUND_SPEED_X: f32 = 120.0;
const REBOUND_SPEED_Y: f32 = -120.0;
const REBOUND_VAR_JUMP_TIME: f32 = 0.15;
const REFLECT_BOUNCE_SPEED: f32 = 220.0;

const SUPER_JUMP_H: f32 = 260.0;
const DUCK_SUPER_JUMP_X_MULT: f32 = 1.25;
const DUCK_SUPER_JUMP_Y_MULT: f32 = 0.5;
const SUPER_WALL_JUMP_SPEED: f32 = -160.0;
const SUPER_WALL_JUMP_VAR_TIME: f32 = 0.25;
const SUPER_WALL_JUMP_H: f32 = 170.0;

const DASH_SPEED: f32 = 240.0;
const END_DASH_SPEED: f32 = 160.0;
const END_DASH_UP_MULT: f32 = 0.75;
const DASH_TIME: f32 = 0.15;
const DASH_COOLDOWN: f32 = 0.2;
const DASH_REFILL_COOLDOWN: f32 = 0.1;
const DASH_ATTACK_TIME: f32 = 0.3;
const DASH_CORNER_CORRECTION: i32 = 4;
const DASH_FLOOR_SNAP: i32 = 3;
const DASH_JUMP_THROUGH_NUDGE: i32 = 6;
const DASH_FREEZE: f32 = 0.05;
const DODGE_SLIDE_SPEED_MULT: f32 = 1.2;

pub const MAX_STAMINA: f32 = 110.0;
const TIRED_STAMINA: f32 = 20.0;
/// 100 / 2.2 per second, as the original writes it.
const CLIMB_UP_COST: f32 = 45.454_544;
const CLIMB_STILL_COST: f32 = 10.0;
const CLIMB_JUMP_COST: f32 = 27.5;
const CLIMB_CHECK: i32 = 2;
const CLIMB_UP_CHECK: i32 = 2;
const CLIMB_NO_MOVE_TIME: f32 = 0.1;
const CLIMB_UP_SPEED: f32 = -45.0;
const CLIMB_DOWN_SPEED: f32 = 80.0;
const CLIMB_SLIP_SPEED: f32 = 30.0;
const CLIMB_ACCEL: f32 = 900.0;
const CLIMB_GRAB_Y_MULT: f32 = 0.2;
const CLIMB_HOP_Y: f32 = -120.0;
const CLIMB_HOP_X: f32 = 100.0;
const CLIMB_HOP_FORCE_TIME: f32 = 0.2;
const CLIMB_JUMP_BOOST_TIME: f32 = 0.2;

const SWIM_Y_SPEED_MULT: f32 = 0.5;
const SWIM_MAX_RISE: f32 = -60.0;
const SWIM_MAX: f32 = 80.0;
const SWIM_UNDERWATER_MAX: f32 = 60.0;
const SWIM_ACCEL: f32 = 600.0;
const SWIM_REDUCE: f32 = 400.0;
const SWIM_DASH_SPEED_MULT: f32 = 0.75;

const LAUNCH_SPEED: f32 = 280.0;
const LAUNCH_CANCEL_THRESHOLD: f32 = 220.0;
const LAUNCH_FREEZE: f32 = 0.1;

const BOOST_TIME: f32 = 0.25;
const BOOST_MOVE_SPEED: f32 = 80.0;
const BOOST_AIM_REACH: f32 = 3.0;

const SQUASH_NO_MOVE_TIME: f32 = 0.1;
const SQUASH_FRICTION: f32 = 800.0;

const DREAM_DASH_SPEED: f32 = 240.0;
const DREAM_DASH_MIN_TIME: f32 = 0.1;
const DREAM_DASH_END_WIGGLE: i32 = 5;

/// The feather's opening animation, which holds the player until it ends.
const FLY_INTRO_FRAMES: u32 = 4;
const FLY_INTRO_FRAME_TIME: f32 = 0.08;
const FLY_INTRO_PAUSE: f32 = 0.1;
const FLY_TRANSFORM_FRICTION: f32 = 1000.0;
const FLY_TIME: f32 = 2.0;
const FLY_START_SPEED: f32 = 250.0;
const FLY_TARGET_SPEED: f32 = 140.0;
const FLY_MAX_SPEED: f32 = 190.0;
const FLY_SLOW_SPEED: f32 = 91.0;
const FLY_ACCEL: f32 = 1000.0;
const FLY_ROTATE_SPEED: f32 = 5.585_053_4;
const FLY_END_NO_BOUNCE_TIME: f32 = 0.2;
const FLY_WALL_BOUNCE: f32 = -0.5;
const FLY_MAX_EXIT_X: f32 = 140.0;
const FLY_EXIT_UP: f32 = -100.0;

const WIND_WALL_DISTANCE: i32 = 3;
const CLIMB_WIND_MULT: f32 = 0.4;
const CLIMB_HOP_NO_WIND_TIME: f32 = 0.3;

const LOW_FRICTION_STOP_TIME: f32 = 0.15;
const GLIDER_BOOST_TIME: f32 = 0.55;
const GLIDER_BOOST_SPEED: f32 = -240.0;
const MIN_HOLD_TIME: f32 = 0.35;
const PICKUP_TIME: f32 = 0.16;
/// Where a carried object sits, from the player's feet.
const CARRY_OFFSET: Vec2 = vec2(0.0, -12.0);
const HOLD_RUN: f32 = 70.0;
const GLIDE_RUN: f32 = 108.000_01;
const THROW_RECOIL: f32 = 80.0;

const WALL_BOOSTER_SPEED: f32 = -160.0;
const WALL_BOOSTER_ACCEL: f32 = 600.0;
const WALL_BOOSTER_LIFT: f32 = -80.0;

/// Its `x` is a negative zero in the original, as in `-Vector2.UnitY`.
const SUMMIT_LAUNCH_SPEED: Vec2 = vec2(-0.0, -240.0);
const SUMMIT_LAUNCH_FREEZE: f32 = 0.01;
const SUMMIT_LAND_GRAVITY: f32 = 800.0;

const SUPER_DASH_TIME: f32 = 0.3;
const SUPER_DASH_EXTRA_ATTACK: f32 = 0.15;
const SUPER_DASH_TURN_SPEED: f32 = 4.188_790_3;
const HICCUP_SPEED: f32 = -60.0;
const HICCUP_VAR_JUMP_TIME: f32 = 0.15;
/// Ten and forty degrees. Dividing `PI` comes out a bit above the original.
const HICCUP_TURN: f32 = 0.174_532_92;
const HICCUP_FLY_TURN: f32 = 0.698_131_7;

const DUMMY_SLOW_DOWN: f32 = 2500.0;
const CASSETTE_WAIT_TIME: f32 = 0.4;
const CASSETTE_FLY_RATE: f32 = 1.6;
const CASSETTE_LAND_TIME: f32 = 0.2;

const DEATH_FREEZE: f32 = 0.05;
const DEATH_KNOCKBACK: f32 = 24.0;
const DEATH_KNOCKBACK_TIME: f32 = 0.5;
const DEATH_EFFECT_TIME: f32 = 0.834;
const RESPAWN_TIME: f32 = 0.6;

/// How far outside the room a chapter's first walk begins.
const WALK_IN_FROM: i32 = 16;
const WALK_IN_SPEED: f32 = 64.0;
const WALK_IN_WAIT_TIME: f32 = 0.3;
const WALK_IN_REST_TIME: f32 = 0.2;

/// How long a player sleeps where a chapter begins, how long the `wakeUp`
/// animation takes, with its 24 images, and the rest after it.
const SLEEP_TIME: f32 = 0.5;
const WAKE_UP_TIME: f32 = 2.4;
const WAKE_UP_REST_TIME: f32 = 0.2;

/// How far below the room a chapter's first jump begins, how long the player waits
/// there, how fast they rise and up to how far above their place. Then they fly on at
/// `JUMP_IN_SPEED`, hang at the top for a moment, and fall.
const JUMP_IN_FROM: i32 = 16;
const JUMP_IN_WAIT_TIME: f32 = 0.5;
const JUMP_IN_RISE_SPEED: f32 = -120.0;
const JUMP_IN_ABOVE: f32 = 8.0;
const JUMP_IN_SPEED: f32 = -100.0;
const JUMP_IN_GRAVITY: f32 = 800.0;
const JUMP_IN_HANG_TIME: f32 = 0.1;

const INPUT_BUFFER_TIME: f32 = 0.08;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

impl Vec2 {
    pub const ZERO: Vec2 = vec2(0.0, 0.0);

    pub fn length(self) -> f32 {
        crate::runtime::calc::length(self)
    }

    fn normalized(self) -> Option<Vec2> {
        (self != Vec2::ZERO).then(|| crate::runtime::calc::normalize(self))
    }

    fn angle(self) -> f32 {
        crate::runtime::calc::angle(self)
    }

    fn from_angle(angle: f32) -> Vec2 {
        crate::runtime::calc::angle_to_vector(angle, 1.0)
    }

    fn dot(self, other: Vec2) -> f32 {
        crate::runtime::calc::dot(self, other)
    }

    fn rotated(self, angle: f32) -> Vec2 {
        crate::runtime::calc::rotate(self, angle)
    }

    /// Turns towards `target` by at most `step` radians, keeping the length.
    fn rotated_towards(self, target: f32, step: f32) -> Vec2 {
        crate::runtime::calc::rotate_towards(self, target, step)
    }
}

impl std::ops::Mul<f32> for Vec2 {
    type Output = Vec2;
    fn mul(self, scale: f32) -> Vec2 {
        vec2(self.x * scale, self.y * scale)
    }
}

impl std::ops::Add for Vec2 {
    type Output = Vec2;
    fn add(self, other: Vec2) -> Vec2 {
        vec2(self.x + other.x, self.y + other.y)
    }
}

impl std::ops::Sub for Vec2 {
    type Output = Vec2;
    fn sub(self, other: Vec2) -> Vec2 {
        vec2(self.x - other.x, self.y - other.y)
    }
}

impl std::ops::AddAssign for Vec2 {
    fn add_assign(&mut self, other: Vec2) {
        *self = *self + other;
    }
}

pub const fn vec2(x: f32, y: f32) -> Vec2 {
    Vec2 { x, y }
}

/// `Math.Sign`: zero has no sign, unlike [`f32::signum`].
fn sign(value: f32) -> i32 {
    i32::from(value > 0.0) - i32::from(value < 0.0)
}

fn approach(value: f32, target: f32, step: f32) -> f32 {
    crate::runtime::calc::approach(value, target, step)
}

fn approach_point(from: Vec2, target: Vec2, step: f32) -> Vec2 {
    crate::runtime::calc::approach_vector(from, target, step)
}

/// Drops what little of a dash's direction rounding left on the other axis.
fn snap_to_axes(direction: Vec2) -> Vec2 {
    if direction.x != 0.0 && direction.x.abs() < 0.001 {
        vec2(0.0, sign(direction.y) as f32)
    } else if direction.y != 0.0 && direction.y.abs() < 0.001 {
        vec2(sign(direction.x) as f32, 0.0)
    } else {
        direction
    }
}

/// The shorter turn from one angle to another.
fn angle_between(from: f32, to: f32) -> f32 {
    crate::runtime::calc::angle_diff(from, to)
}

/// A whole-pixel area. Its right and bottom edges are exclusive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn right(self) -> i32 {
        self.x + self.width
    }

    pub const fn bottom(self) -> i32 {
        self.y + self.height
    }

    pub const fn overlaps(self, other: Rect) -> bool {
        self.x < other.right()
            && self.right() > other.x
            && self.y < other.bottom()
            && self.bottom() > other.y
    }

    #[must_use]
    pub const fn offset(self, x: i32, y: i32) -> Rect {
        Rect::new(self.x + x, self.y + y, self.width, self.height)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Facing {
    Left,
    Right,
}

impl Facing {
    pub const fn sign(self) -> i32 {
        match self {
            Facing::Left => -1,
            Facing::Right => 1,
        }
    }

    const fn from_sign(sign: i32) -> Option<Facing> {
        match sign {
            1.. => Some(Facing::Right),
            0 => None,
            _ => Some(Facing::Left),
        }
    }
}

/// Names a solid for as long as it exists. The world picks the numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SolidId(pub u32);

/// Names a booster. The world picks the numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BoosterId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Solid {
    pub position: (i32, i32),
    pub lift_speed: Vec2,
}

/// Names something the player can carry. The world picks the numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HoldableId(pub u32);

/// Something to carry, as the player finds it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Holdable {
    pub id: HoldableId,
    /// The middle of its foot.
    pub position: Vec2,
    /// Theo's crystal is heavy, and slows the player's run. A glider is not,
    /// and slows their fall.
    pub heavy: bool,
}

/// What a solid does when the player dashes into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DashCollision {
    /// Nothing special. The player stops, as at a plain wall.
    Normal,
    /// The solid reacted, and stops a dash. A red dash keeps its speed.
    Stop,
    /// As `Stop`, but also stops a red dash that comes in sideways.
    StopRed,
    /// Knock the player back and up.
    Rebound,
    /// Send the player straight back.
    Bounce,
    /// Keep the player's speed.
    Ignore,
}

/// A one-way platform can have more than one surface, but only one top.
pub trait JumpThrough: Copy {
    fn top(self) -> i32;
    fn overlaps(self, area: Rect) -> bool;
}

impl JumpThrough for Rect {
    fn top(self) -> i32 {
        self.y
    }

    fn overlaps(self, area: Rect) -> bool {
        self.overlaps(area)
    }
}

/// The room as the player sees it.
///
/// Queries cover only what is collidable now. Where several things match, the
/// world must pick in a fixed order, or replays will drift.
pub trait World {
    /// The current room. Walls outside it cannot be climbed or jumped from.
    fn bounds(&self) -> Rect;

    /// The first solid in `area`.
    fn solid_in(&self, area: Rect) -> Option<SolidId>;

    /// The state of a solid, or `None` once it is gone or not collidable.
    fn solid(&self, id: SolidId) -> Option<Solid>;

    /// The top rectangle of every jump-through platform that overlaps `area`.
    fn jump_throughs_in(&self, area: Rect) -> Vec<Rect>;

    /// A jump-through only catches a falling body from outside the platform.
    /// Worlds with compound platforms test all parts together.
    fn jump_through_below(&self, hitbox: Rect, distance: i32) -> bool {
        let below = self.jump_throughs_in(hitbox.offset(0, distance));
        below.into_iter().any(|platform| !hitbox.overlaps(platform))
    }

    /// The first jump-through platform that overlaps `to` but not `from`. Only
    /// needed if any of them reacts to a dash, as those joined to Farewell's
    /// floating blocks do. Its ID goes to [`World::dashed_into`] and nowhere
    /// else, and must not be that of a solid.
    fn jump_through_entered(&self, _from: Rect, _to: Rect) -> Option<SolidId> {
        None
    }

    /// The first dream block in `area` that the player can dash through. Leave
    /// out all of them while the session lacks the dream dash.
    /// [`World::solid_in`] must report them too, since they are solid to
    /// everything but a dash.
    fn dream_block_in(&self, _area: Rect) -> Option<SolidId> {
        None
    }

    /// Whether `area` holds a solid that is not a dream block. A world with
    /// dream blocks must override this.
    fn solid_besides_dream_in(&self, area: Rect) -> bool {
        self.solid_in(area).is_some()
    }

    /// The speed of the wind. It only stops the player grabbing a wall whose
    /// foot is higher up. [`Player::wind_move`] does the pushing.
    fn wind(&self) -> Vec2 {
        Vec2::ZERO
    }

    /// Whether `booster` keeps the player from dashing or jumping out of its
    /// red dash. Only the chapter 9 hub's booster does, once it has set off.
    fn booster_locked(&self, _booster: BoosterId) -> bool {
        false
    }

    /// The area of the first body of water that overlaps `area`.
    fn water_in(&self, _area: Rect) -> Option<Rect> {
        None
    }

    /// Whether `area` holds a solid that refills dashes. Only the original's
    /// `NegaBlock` does not.
    fn refills_dash(&self, area: Rect) -> bool {
        self.solid_in(area).is_some()
    }

    /// Whether spikes overlap `area`. `pointing` limits the test to spikes
    /// that point that way.
    fn spikes_in(&self, _area: Rect, _pointing: Option<Facing>) -> bool {
        false
    }

    /// Whether `area` holds a surface too slick to climb, such as ice. With
    /// `edge`, only those that also rule out wall slides and wall jumps count.
    fn unclimbable_in(&self, _area: Rect, _edge: bool) -> bool {
        false
    }

    /// Whether a ledge blocker overlaps `area`.
    fn ledge_blocked(&self, _area: Rect) -> bool {
        false
    }

    /// Override this for blockers that depend on the player's body or facing.
    /// Hops and boosts use the original body, dash corrections the displaced hurtbox.
    fn ledge_blocked_for(&self, area: Rect, _player: Hitbox, _facing: Facing) -> bool {
        self.ledge_blocked(area)
    }

    /// Whether the core is cold, which makes floors slippery.
    fn cold(&self) -> bool {
        false
    }

    /// Whether the room has low gravity.
    fn space(&self) -> bool {
        false
    }

    /// Dash listeners run before the player checks the blocks underfoot.
    fn dash_started(&mut self, _direction: Vec2) {}

    /// Each overlapping swap block's direction and whether it is moving
    /// towards its target, in map order.
    fn swap_blocks_in(&self, _area: Rect) -> impl Iterator<Item = ((i32, i32), bool)> {
        std::iter::empty()
    }

    /// The player dashed into `platform` while moving in `direction`. It is a
    /// solid, or a jump-through platform from [`World::jump_through_entered`].
    fn dashed_into(&mut self, _platform: SolidId, _direction: (i32, i32)) -> DashCollision {
        DashCollision::Normal
    }

    /// `solid` stopped the player, who was moving in `direction`.
    fn collided(&mut self, _solid: SolidId, _direction: (i32, i32)) {}

    /// The player came out of a dream block. One that works only once must go
    /// at once, before the player moves again.
    fn left_dream_block(&mut self, _block: SolidId) {}

    /// The player dashed out of `booster`, which now follows them until they
    /// leave [`State::Dash`] or [`State::RedDash`].
    fn booster_dashed(&mut self, _booster: BoosterId, _direction: Vec2) {}

    /// The player was bounced out of `booster` without dashing.
    fn booster_released(&mut self, _booster: BoosterId) {}

    /// Picks up the first object whose pickup area overlaps `area`, and returns
    /// it. Skip one let go too recently: a tenth of a second for Theo's
    /// crystal, 0.3 seconds for a glider. Do not skip the one in the player's
    /// hands, since a launch can pick it up afresh.
    fn pick_up(&mut self, _area: Rect) -> Option<Holdable> {
        None
    }

    /// Move `object`, which the player holds, to `position`.
    fn carry(&mut self, _object: HoldableId, _position: Vec2) {}

    /// The player lets go of `object`. `force` is zero for a drop, a whole step
    /// sideways for a throw, and less when something knocked it away. As in
    /// `Holdable.Release`, the world should first move it clear of solids.
    fn release(&mut self, _object: HoldableId, _force: Vec2) {}

    /// How far the current frame of the player's sprite lowers a carried
    /// object: `carry` in `Sprites.xml`, times the sprite's vertical scale.
    fn hands_offset(&self) -> f32 {
        0.0
    }

    /// Whether `area` touches a wall booster on a wall that a player facing
    /// `facing` would climb. Report iced ones too: [`World::unclimbable_in`]
    /// is what makes them slick.
    fn wall_booster_in(&self, _area: Rect, _facing: Facing) -> bool {
        false
    }

    /// Breaks a crystal spinner in `area`, for a summit launch. Returns
    /// whether there was one.
    fn break_spinner(&mut self, _area: Rect) -> bool {
        false
    }

    /// The seconds until the next hiccup, at random from 1.2 to 1.8.
    fn next_hiccup(&mut self) -> f32 {
        1.5
    }

    /// The player hiccuped.
    fn hiccuped(&mut self) {}
}

/// The state of the controls on one tick. The directions run from 0 to 1, and
/// a key is always 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Controls {
    pub left: f32,
    pub right: f32,
    pub up: f32,
    pub down: f32,
    pub jump: bool,
    pub dash: bool,
    pub crouch_dash: bool,
    /// Whether any key of the button went down on this tick. A second key counts
    /// while the first one is still held.
    pub jump_pressed: bool,
    pub dash_pressed: bool,
    pub crouch_dash_pressed: bool,
    pub grab: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct Button {
    /// Whether it is down, even while the input is disabled, so that a button
    /// held until the end of a scene does not count as a new press.
    down: bool,
    held: bool,
    pressed: bool,
    buffer: f32,
}

impl Button {
    fn update(&mut self, down: bool, pressed: bool, disabled: bool, step: f32) {
        self.pressed = ((down && !self.down) || pressed) && !disabled;
        self.down = down;
        self.held = down && !disabled;
        self.buffer -= step;
        if self.pressed {
            self.buffer = INPUT_BUFFER_TIME;
        } else if !self.held {
            // Letting go drops the buffered press.
            self.buffer = 0.0;
        }
    }

    /// Reads as up until the next update.
    fn release(&mut self) {
        self.held = false;
        self.pressed = false;
        self.buffer = 0.0;
    }

    /// Clearing the buffer does not hide a press made on this very tick.
    fn pressed(self) -> bool {
        self.pressed || self.buffer > 0.0
    }
}

/// One direction of a stick, or a pair of keys. When both sides are held
/// equally the newer one wins.
#[derive(Clone, Copy, Debug, Default)]
struct Axis {
    value: f32,
    turned: bool,
}

impl Axis {
    fn update(&mut self, negative: f32, positive: f32) {
        if negative > 0.0 && positive > 0.0 {
            let was_positive = self.value > 0.0;
            if self.value != 0.0 {
                self.value = if was_positive == self.turned {
                    positive
                } else {
                    -negative
                };
            }
            self.turned = true;
        } else {
            self.turned = false;
            self.value = positive - negative;
        }
    }

    /// The whole-step axes read each side against a threshold.
    fn update_step(&mut self, negative: f32, positive: f32, threshold: f32) {
        let step = |amount: f32| f32::from(u8::from(amount >= threshold));
        self.update(step(negative), step(positive));
    }
}

/// Turns [`Controls`] into what the player reads: buffered buttons, stepped
/// movement and an aim.
#[derive(Clone, Copy, Debug)]
pub struct PlayerInput {
    /// Seconds per tick. See [`PlayerInput::set_step`].
    step: f32,
    move_x: Axis,
    move_y: Axis,
    /// As `move_y`, but a stick need not be pushed as far.
    glide_y: Axis,
    aim_x: Axis,
    aim_y: Axis,
    jump: Button,
    dash: Button,
    crouch_dash: Button,
    /// Talk blocks specific actions while over a prompt. It does not consume
    /// either button or restart its buffer when the player leaves.
    pub(crate) talking: bool,
    grab: bool,
    /// Set while a scene keeps the controls from the player: what grab reads.
    disabled: Option<bool>,
}

impl Default for PlayerInput {
    fn default() -> PlayerInput {
        PlayerInput {
            step: DELTA,
            move_x: Axis::default(),
            move_y: Axis::default(),
            glide_y: Axis::default(),
            aim_x: Axis::default(),
            aim_y: Axis::default(),
            jump: Button::default(),
            dash: Button::default(),
            crouch_dash: Button::default(),
            talking: false,
            grab: false,
            disabled: None,
        }
    }
}

impl PlayerInput {
    /// As [`Player::set_step`]: a press stays buffered for longer in slow
    /// motion. Set it before [`PlayerInput::update`].
    pub fn set_step(&mut self, seconds: f32) {
        self.step = seconds;
    }

    /// Stepped movement for the player sprite's current tick.
    pub fn render_state(&self) -> (i32, i32) {
        (self.move_x(), self.move_y())
    }

    pub fn update(&mut self, controls: &Controls) {
        let disabled = self.disabled.is_some();
        self.jump
            .update(controls.jump, controls.jump_pressed, disabled, self.step);
        self.dash
            .update(controls.dash, controls.dash_pressed, disabled, self.step);
        self.crouch_dash.update(
            controls.crouch_dash,
            controls.crouch_dash_pressed,
            disabled,
            self.step,
        );
        self.grab = self.disabled.unwrap_or(controls.grab);
        if disabled {
            return;
        }
        self.move_x.update_step(controls.left, controls.right, 0.3);
        self.move_y.update_step(controls.up, controls.down, 0.7);
        self.glide_y.update_step(controls.up, controls.down, 0.3);

        // The stronger side of the stick wins outright.
        let stronger = |a: f32, b: f32| (if a < b { 0.0 } else { a }, if b < a { 0.0 } else { b });
        let (left, right) = stronger(controls.left, controls.right);
        let (up, down) = stronger(controls.up, controls.down);
        self.aim_x.update(left, right);
        self.aim_y.update(up, down);
        if self.aim().length() < 0.25 {
            self.aim_x.value = 0.0;
            self.aim_y.value = 0.0;
        }
    }

    /// Keeps the controls from the player, for a scene that leaves them in
    /// their own state, as the original's `MInput.Disabled` does. Buttons read
    /// as up, but the directions stay as they were. `grab` is what the grab
    /// setting makes of a button that is up. Go on calling
    /// [`PlayerInput::update`] each tick.
    pub fn disable(&mut self, grab: bool) {
        self.disabled = Some(grab);
        self.grab = grab;
        self.jump.release();
        self.dash.release();
        self.crouch_dash.release();
    }

    /// Gives the controls back, from the next [`PlayerInput::update`] on.
    pub fn enable(&mut self) {
        self.disabled = None;
    }

    /// Sets the directions of movement, each -1, 0 or 1, but not the aim. They
    /// hold until the next update, or for as long as the input is disabled.
    pub fn set_moves(&mut self, x: i32, y: i32) {
        self.move_x.value = x as f32;
        self.move_y.value = y as f32;
    }

    /// The vertical direction the player steers a glider in: -1, 0 or 1.
    pub fn steer_y(&self) -> i32 {
        self.glide_y.value as i32
    }

    fn move_x(&self) -> i32 {
        self.move_x.value as i32
    }

    fn move_y(&self) -> i32 {
        self.move_y.value as i32
    }

    pub(crate) fn jump_pressed(&self) -> bool {
        self.jump.pressed()
    }

    /// The current analog aim, after keyboard priority, overlap handling and
    /// the original radial dead zone. Read-only for other input consumers.
    pub(crate) fn aim(&self) -> Vec2 {
        vec2(self.aim_x.value, self.aim_y.value)
    }

    /// The direction a dash would take: the aim snapped to eight directions, or
    /// `facing` when there is none.
    pub fn dash_aim(&self, facing: Facing) -> Vec2 {
        use std::f32::consts::{FRAC_PI_2, FRAC_PI_8, PI};
        let aim = self.aim();
        if aim == Vec2::ZERO {
            return vec2(1.0, 0.0) * facing.sign() as f32;
        }
        let angle = aim.angle();
        // Upward diagonals get five more degrees on each side.
        let up = if angle < 0.0 { 1.0 } else { 0.0 };
        let reach = FRAC_PI_8 - up * 0.087_266_46;
        let near = |target: f32| angle_between(angle, target).abs() < reach;
        if near(0.0) {
            vec2(1.0, 0.0)
        } else if near(PI) {
            vec2(-1.0, 0.0)
        } else if near(-FRAC_PI_2) {
            vec2(0.0, -1.0)
        } else if near(FRAC_PI_2) {
            vec2(0.0, 1.0)
        } else {
            let diagonal = vec2(sign(aim.x) as f32, sign(aim.y) as f32);
            diagonal.normalized().unwrap_or(Vec2::ZERO)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Normal,
    Climb,
    Dash,
    Swim,
    Launch,
    /// Held inside a booster.
    Boost,
    /// Carried by a red booster until something stops it.
    RedDash,
    /// Pressed against what stopped a red dash.
    Squash,
    /// Passing through a dream block.
    DreamDash,
    /// Flying with a feather.
    Fly,
    /// Lifting something, in mid air if need be, before carrying it.
    Pickup,
    /// Rising to the next part of the summit, through anything soft.
    SummitLaunch,
    /// Arriving there and landing. The player has no control.
    SummitLand,
    /// In a scene. The player falls and comes to a stop, but does not turn.
    Dummy,
    /// The bird's first dash, including its landing or climb up the ledge.
    BirdDashTutorial,
    /// The gondola places the player and chooses their sprite. The rest of
    /// the player turn, including collisions, still runs.
    Frozen,
    /// Carried back by a cassette's bubble, through everything. Nothing that
    /// works by touch reaches the player. See [`Player::cassette_flight`].
    CassetteFlight,
    /// Drawn towards the boss until she pushes the player away.
    Attract,
    /// Held by one of Farewell's birds, which is about to throw them.
    BirdFling,
    /// Flying back to the spawn point. The player has no control.
    Respawn,
    /// Walking into the room as a chapter begins. The player has no control, but
    /// triggers and whatever works by touch see them.
    WalkIn,
    /// Waking up where a chapter begins. As in [`State::WalkIn`], the player has
    /// no control, but is there for everything else.
    WakeUp,
    /// Farewell's step and pause at the chapter entrance.
    ThinkForABit,
    /// The jump into low gravity during Farewell's arrival on the moon.
    MoonJump,
    /// The fall down the Temple's first shaft. See [`Player::start_temple_fall`].
    TempleFall,
    /// The body is being knocked back or is bursting. See [`Player::death`].
    Dead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Jump {
    Normal,
    Climb,
    /// Away from a wall, in this direction.
    Wall(Facing),
    /// Out of a dash along the ground.
    Super,
    /// Out of a ducked dash along the ground.
    SuperSlide,
    /// Out of an upward dash beside a wall, in this direction.
    SuperWall(Facing),
}

/// What the rest of the game may react to with sound, dust or a pause.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    /// Pause the game, but not input, for this many seconds. If a pause is
    /// already running, the longer of the two holds.
    Freeze(f32),
    Jumped(Jump),
    /// `second` is set for the first dash of a pair.
    Dashed {
        direction: Vec2,
        second: bool,
    },
    /// Shift the camera before the player takes their first step in Farewell.
    LookAround,
    /// The tutorial shakes the view without counting a normal dash.
    BirdDash(Vec2),
    /// Landed at this falling speed.
    Landed(f32),
    /// The Temple shaft's landing coroutine reached the ground. The level owns
    /// its sound, shake, particles and pose; this carries the dash-dependent pose.
    TempleLanded { dashes: i32 },
    Grabbed,
    LetGo,
    /// A horizontal toss of a held object, including a glider.
    ThrewHeld,
    ClimbedLedge,
    /// The death knockback ended and the body burst.
    Burst,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inventory {
    pub dashes: i32,
    /// Whether landing, swimming and springs refill dashes. The core levels
    /// turn this off.
    pub refills: bool,
}

impl Default for Inventory {
    fn default() -> Inventory {
        Inventory {
            dashes: 1,
            refills: true,
        }
    }
}

/// How many dashes an assist gives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DashMode {
    #[default]
    Normal,
    Two,
    /// Two dashes that come back even in mid air.
    Infinite,
}

/// The assist and variant options that change how the player moves. The rest,
/// such as game speed and mirror mode, are for the level.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Assists {
    /// Only [`Player::kill`] kills the player. The level must keep them in the
    /// room. It must also leave a solid that has moved into them out of its
    /// answers as a [`World`], and not report its moves, until they are clear.
    pub invincible: bool,
    /// Leave this `Normal` during a cutscene.
    pub dash_mode: DashMode,
    /// Holds the game at the start of a dash. See [`Player::choosing_dash`].
    pub dash_assist: bool,
    pub infinite_stamina: bool,
    pub three_sixty_dashing: bool,
    pub no_grabbing: bool,
    pub low_friction: bool,
    /// Longer dashes that can turn, and that another dash can cut short.
    pub super_dashing: bool,
    pub hiccups: bool,
}

/// The body after a death. It moves in fractions of a pixel and ignores walls.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Death {
    pub position: Vec2,
    /// How far the burst has run, from 0 to 1. `None` during the knockback.
    pub burst: Option<f32>,
    /// Set when the level should wipe the screen and reload.
    pub finished: bool,
    from: Vec2,
    knockback: Vec2,
    step: DeathStep,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum DeathStep {
    Hit,
    StartKnockback,
    Knockback { wait: f32, tween: f32 },
    Burst { wait: f32 },
}

impl Death {
    /// Adjusted knockback direction and eased progress for the dead body's sprite.
    pub fn render_state(&self) -> (Vec2, f32) {
        let progress = match &self.step {
            DeathStep::Knockback { tween, .. } => Self::ease_knockback(*tween),
            DeathStep::Hit | DeathStep::StartKnockback => 0.0,
            DeathStep::Burst { .. } => 1.0,
        };
        (self.knockback, progress)
    }

    /// CubeOut of the elapsed fraction, shared by movement and rendering so
    /// their position, scale and rotation cannot drift to different curves.
    fn ease_knockback(tween: f32) -> f32 {
        let left = tween.max(0.0) / DEATH_KNOCKBACK_TIME;
        // Ease out along a cube, rounding where the original does.
        let left = f64::from(1.0 - (1.0 - left));
        1.0 - (left * left * left) as f32
    }

    fn new(position: Vec2, direction: Vec2, facing: Facing) -> Death {
        // A mostly vertical hit is turned half a radian towards the player's
        // back. One that is mostly sideways keeps its length and direction.
        let knockback = if direction == Vec2::ZERO || direction.x.abs() > direction.y.abs() {
            direction
        } else {
            let back = vec2(-facing.sign() as f32, 0.0).angle();
            let angle = direction.angle();
            let turn = angle_between(angle, back);
            Vec2::from_angle(if turn.abs() < 0.5 {
                back
            } else {
                angle + turn.clamp(-0.5, 0.5)
            })
        };
        Death {
            position,
            burst: None,
            finished: false,
            from: position,
            knockback,
            step: DeathStep::Hit,
        }
    }

    fn update(&mut self, events: &mut Vec<Event>, step: f32) {
        match &mut self.step {
            DeathStep::Hit if self.knockback == Vec2::ZERO => self.start_burst(events),
            DeathStep::Hit => {
                events.push(Event::Freeze(DEATH_FREEZE));
                self.step = DeathStep::StartKnockback;
            }
            DeathStep::StartKnockback => {
                self.step = DeathStep::Knockback {
                    wait: DEATH_KNOCKBACK_TIME * 0.75,
                    tween: DEATH_KNOCKBACK_TIME,
                };
            }
            DeathStep::Knockback { wait, tween } => {
                if *wait <= 0.0 {
                    return self.start_burst(events);
                }
                *wait -= step;
                *tween -= step;
                let eased = Self::ease_knockback(*tween);
                let to = self.from + self.knockback * DEATH_KNOCKBACK;
                self.position = self.from + (to + self.from * -1.0) * eased;
            }
            DeathStep::Burst { wait } => {
                let burst = self.burst.unwrap_or(0.0);
                self.burst = Some(approach(burst, 1.0, step / DEATH_EFFECT_TIME));
                if *wait > 0.0 {
                    *wait -= step;
                } else {
                    self.finished = true;
                }
            }
        }
    }

    fn start_burst(&mut self, events: &mut Vec<Event>) {
        self.position.y -= 5.0;
        self.burst = Some(0.0);
        self.step = DeathStep::Burst {
            wait: DEATH_EFFECT_TIME * 0.65,
        };
        events.push(Event::Burst);
    }
}

/// The timed part of a state. The original runs these as coroutines.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Routine {
    /// Entered this tick, and waiting for the next one to read the aim. A
    /// scene can set the direction instead.
    DashStarted(Option<Vec2>),
    DashAiming(Option<Vec2>),
    Dashing {
        wait: f32,
        swap_cancel: Vec2,
    },
    BoostStarted,
    Boosting(f32),
    RedDashStarted,
    RedDashAiming,
    /// Slowing down while the opening animation plays.
    FlyIntro,
    FlyPause(f32),
    PickupStarted,
    /// Lifting. The speed and jump come back afterwards.
    Lifting {
        speed: Vec2,
        var_jump: f32,
    },
    Lifted {
        speed: Vec2,
        var_jump: f32,
    },
    /// Below the room, about to fly up to `goal`, a height. See
    /// [`Player::flying_in`].
    EntryWaiting {
        wait: f32,
        goal: i32,
    },
    EntryRising {
        goal: i32,
    },
    EntrySlowing,
    EntryHanging(f32),
    EntryFalling,
    SummitArriving,
    SummitRising,
    SummitSlowing,
    /// Hanging in the air.
    SummitHanging(f32),
    /// The original waits again here, which takes a tick more than one wait.
    SummitPausing(f32),
    SummitFalling,
    SummitSettling(f32),
    WalkInStarted,
    WalkInWaiting {
        to: (i32, i32),
        wait: f32,
    },
    WalkingIn {
        to: (i32, i32),
    },
    /// The rest at the end of a chapter's way in, be it a walk or a wake-up.
    WalkInResting(f32),
    JumpInStarted,
    JumpInWaiting {
        to: (i32, i32),
        wait: f32,
    },
    /// `y` is their height between pixels, as the game stores it.
    JumpInRising {
        to: (i32, i32),
        y: f32,
    },
    JumpInSlowing {
        to: (i32, i32),
    },
    JumpInHanging {
        to: (i32, i32),
        wait: f32,
    },
    JumpInFalling {
        to: (i32, i32),
    },
    ThinkingStarted,
    BeforeStep(f32),
    SteppingTo(i32),
    BeforeLookingLeft(f32),
    LookingLeft(f32),
    WakeUpStarted,
    Sleeping(f32),
    WakingUp(f32),
    /// Falling down the Temple shaft, then resting after its landing.
    TempleFalling(TempleFall),
    BirdDash(BirdDash),
    CassetteStarted,
    CassetteWaiting(f32),
    CassetteFlying,
    CassetteLanding(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum BirdDash {
    Started,
    Aiming,
    Dashing(f32),
    Falling,
    Catch,
    Holding(f32),
    Climbing,
    Jumping,
    Walking(f32),
    Sliding,
}

/// The phases of the Temple shaft's own coroutine.
#[derive(Clone, Copy, Debug, PartialEq)]
enum TempleFall {
    /// The first update has run; wait for the ground before moving by speed.
    Started,
    Falls,
    /// The landing effects have been emitted; count the coroutine's one second.
    Lands(f32),
}

/// The way back to a cassette room's entrance, along a curve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CassetteFlight {
    /// Set from the first update on. Until the flight ends, the player is in
    /// front of everything, the backdrop shows and retrying is off.
    pub has_begun: bool,
    /// Whether the curve moved the player in this tick. The camera then goes
    /// straight to its target.
    pub follows: bool,
    from: Vec2,
    control: Vec2,
    target: Vec2,
    progress: f32,
}

impl CassetteFlight {
    /// Moves on by `step` of the way. Rounds where the original does.
    fn advance(&mut self, step: f32) -> Vec2 {
        self.follows = true;
        self.progress = approach(self.progress, 1.0, step);
        let angle = f64::from(std::f32::consts::PI) * f64::from(self.progress);
        let eased = (f64::from(-(angle.cos() as f32)) / 2.0 + 0.5) as f32;
        let left = 1.0 - eased;
        let middle = (2.0 * f64::from(left) * f64::from(eased)) as f32;
        self.from * (left * left) + self.control * middle + self.target * (eased * eased)
    }
}

/// Moves a carried object from where it was found to above the head.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Lift {
    from: Vec2,
    left: f32,
    /// Set in the tick that starts it. It moves from the next one.
    new: bool,
}

impl Lift {
    /// Moves on by `step` seconds. Returns the object's offset from the player.
    fn advance(&mut self, step: f32) -> Vec2 {
        self.left -= step;
        let progress = 1.0 - self.left.max(0.0) / PICKUP_TIME;
        // Ease in and out along a cube. Every step rounds as the original does.
        let cube = |t: f32| (f64::from(t) * f64::from(t) * f64::from(t)) as f32;
        let eased = if progress <= 0.5 {
            cube(progress * 2.0) / 2.0
        } else {
            let out = 1.0 - (f64::from(progress) * 2.0 - 1.0) as f32;
            ((1.0 - f64::from(cube(out))) as f32 / 2.0) + 0.5
        };
        let bend = vec2(
            self.from.x + (sign(self.from.x) * 2) as f32,
            CARRY_OFFSET.y - 2.0,
        );
        let before = 1.0 - eased;
        let (e, b) = (f64::from(eased), f64::from(before));
        self.from * (b * b) as f32 + bend * (2.0 * b * e) as f32 + CARRY_OFFSET * (e * e) as f32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Standing,
    Ducking,
    Flying,
}

/// A shape's hitbox, or its smaller hurtbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Collider {
    shape: Shape,
    hurt: bool,
}

impl Collider {
    const fn body(shape: Shape) -> Collider {
        Collider { shape, hurt: false }
    }

    fn at(self, position: Vec2) -> Hitbox {
        let local = self.area((0, 0));
        Hitbox {
            position,
            offset: vec2(local.x as f32, local.y as f32),
            size: vec2(local.width as f32, local.height as f32),
        }
    }

    const fn area(self, (x, y): (i32, i32)) -> Rect {
        match (self.shape, self.hurt) {
            (Shape::Standing, false) => Rect::new(x - 4, y - 11, 8, 11),
            (Shape::Standing, true) => Rect::new(x - 4, y - 11, 8, 9),
            (Shape::Ducking, false) => Rect::new(x - 4, y - 6, 8, 6),
            (Shape::Ducking, true) => Rect::new(x - 4, y - 6, 8, 4),
            (Shape::Flying, false) => Rect::new(x - 4, y - 10, 8, 8),
            (Shape::Flying, true) => Rect::new(x - 3, y - 9, 6, 6),
        }
    }
}

#[derive(Clone, Copy)]
enum OnHit {
    Ignore,
    Collide,
    /// Pushed by a solid that now covers this area.
    Squish(Rect),
}

/// Emissions chosen during movement, before collisions and the next state
/// can replace the speed and wall contact that caused them.
#[derive(Clone, Copy, Debug)]
pub(crate) enum MotionParticle {
    Slide,
    Dash,
    /// Off in a red bubble.
    RedDash,
    SummitLand,
    SummitLaunch,
}

#[derive(Clone, Debug)]
pub struct Player {
    pub(crate) motion_particle: Option<MotionParticle>,
    // These callbacks can occur between movement events. Keep them out of the
    // public event stream used by replay, rendering and movement consumers.
    audio_cues: Vec<Cue>,
    was_ducking: bool,
    dream_jump_sound: bool,
    pub speed: Vec2,
    pub facing: Facing,
    pub dashes: i32,
    pub stamina: f32,
    pub inventory: Inventory,
    /// A trigger pulls this player's view. A replacement player starts without it.
    pub(crate) camera_anchor: Option<crate::triggers::Anchor>,
    assists: Assists,
    /// Seconds per tick. See [`Player::set_step`].
    pub(crate) step: f32,
    pub(crate) idle_timer: f32,

    position: (i32, i32),
    /// The part of the movement too small to have moved a pixel yet.
    remainder: Vec2,
    /// What the position itself has beyond whole pixels, with its sign.
    /// Cassette flight, the gondola and a Summit ascent can all set it.
    fraction: Vec2,
    cassette_flight: Option<CassetteFlight>,
    attract_target: Vec2,
    state: State,
    routine: Option<Routine>,
    /// A scripted walk owns horizontal speed until it yields to friction.
    dummy_moving: bool,
    /// Whether DummyUpdate slows horizontal speed above 90 and applies friction.
    dummy_friction: bool,
    dummy_maxspeed: bool,
    pub(crate) dummy_gravity: bool,
    /// The scene owns this clip until automatic motion selection resumes.
    pub(crate) dummy_animation: Option<&'static str>,
    /// DummyUpdate chooses the pose after friction, before a wall or
    /// ceiling can stop this step.
    pub(crate) dummy_animation_speed: Vec2,
    /// What touches solids. A bounce out of a flight can leave its shape here
    /// after the state has changed, as in the original.
    collider: Collider,
    hurt_shape: Shape,
    on_ground: bool,
    was_on_ground: bool,
    /// The direction used this turn, including forced movement after a ledge hop.
    pub(crate) move_x: i32,
    move_y: i32,
    last_aim: Vec2,
    /// Whether `last_aim` came from the stick rather than from `facing`.
    has_aim: bool,
    events: Vec<Event>,

    lift_speed: Vec2,
    last_lift_speed: Vec2,
    lift_timer: f32,

    max_fall: f32,
    jump_grace: f32,
    auto_jump: bool,
    auto_jump_timer: f32,
    var_jump_speed: f32,
    var_jump_timer: f32,
    force_move_x: i32,
    force_move_timer: f32,

    wall_slide_timer: f32,
    wall_slide_dir: i32,
    wall_speed_timer: f32,
    wall_speed: f32,
    wall_boost_dir: i32,
    wall_boost_timer: f32,

    climb_no_move_timer: f32,
    last_climb_move: i32,
    /// Set while the player slides down a wall with grab held, so that a
    /// moving wall still carries them.
    climb_trigger_dir: i32,
    /// The state that death cut short. See [`Player::was_riding_solid`].
    died_in: State,
    hop_solid: Option<(SolidId, (i32, i32))>,
    hop_wait_x: i32,
    hop_wait_speed: f32,

    dash_direction: Vec2,
    dash_cooldown: f32,
    dash_refill_cooldown: f32,
    dash_attack: f32,
    dash_started_on_ground: bool,
    dash_crouch: bool,
    /// Set until a super dash hits something.
    dash_can_turn: bool,
    /// Whether dash has been pressed yet, while the player picks a direction.
    dash_choice: Option<bool>,
    dash_second: bool,
    dash_announced: bool,
    before_dash_speed: Vec2,

    /// The booster that holds the player, or whose dash has yet to start.
    booster: Option<BoosterId>,
    last_booster: Option<BoosterId>,
    boost_target: Vec2,
    boost_red: bool,
    squash_timer: f32,

    dream_block: Option<SolidId>,
    dream_min_timer: f32,
    /// Set from a sideways exit out of a dream block until the next landing.
    dream_jump: bool,

    fly_transforming: bool,
    fly_timer: f32,
    fly_speed_lerp: f32,
    fly_direction: Vec2,
    /// The frame of the opening animation, and the time spent on it.
    fly_intro: Option<(u32, f32)>,

    no_wind_timer: f32,
    /// The wind controller can run after the player has chosen this tick's pose.
    pub(crate) wind_direction: Vec2,
    pub(crate) wind_timeout: f32,
    /// Set from an upward wind until the end of the next update.
    wind_moved_up: bool,
    /// Set until the player first moves after a respawn. Wind waits for that.
    just_respawned: bool,

    launch_target_x: Option<f32>,
    launch_boost_timer: f32,
    launch_boost_speed: f32,
    summit_target_x: f32,
    /// Where the bird is that holds the player.
    bird: Vec2,
    /// The middle of the Temple shaft, used only by `TempleFall`.
    temple_shaft_middle: f32,

    /// What the player holds, and whether it is heavy.
    held: Option<(HoldableId, bool)>,
    carry_offset: Vec2,
    lift: Option<Lift>,
    min_hold_timer: f32,
    /// Set while down steers a glider, so that landing with it held does not
    /// drop the glider and duck.
    glide_down: bool,
    /// For this long, a glider picked up passes on the speed of a dash or jump.
    glider_boost: f32,
    glider_boost_direction: Vec2,

    wall_boosting: bool,
    /// Until this runs out, low friction does not apply in the air or on land.
    low_friction_stop: f32,
    hiccup_timer: f32,

    respawn_timer: f32,
    /// Seconds left in which a landing plays a footstep after a climb hop.
    play_footstep_on_land: f32,
    /// Whether the next landing with a platform is silent, after a room change.
    muffle_landing: bool,
    /// The way of [`State::WalkIn`]. The level sets `facing` by the spawn point
    /// first, as the original does.
    walk_in_facing: Facing,
    death: Option<Death>,
}

impl Player {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        tour.one("player", &mut self.position);
    }

    /// A player standing at `position`, which is the middle of the feet.
    pub fn new(position: (i32, i32), inventory: Inventory) -> Player {
        Player {
            speed: Vec2::ZERO,
            facing: Facing::Right,
            dashes: inventory.dashes,
            stamina: MAX_STAMINA,
            inventory,
            camera_anchor: None,
            assists: Assists::default(),
            step: DELTA,
            idle_timer: 0.0,
            position,
            remainder: Vec2::ZERO,
            fraction: Vec2::ZERO,
            cassette_flight: None,
            attract_target: Vec2::ZERO,
            state: State::Normal,
            routine: None,
            dummy_moving: false,
            dummy_friction: true,
            dummy_maxspeed: true,
            dummy_gravity: true,
            dummy_animation: None,
            dummy_animation_speed: Vec2::ZERO,
            collider: Collider::body(Shape::Standing),
            hurt_shape: Shape::Standing,
            on_ground: false,
            was_on_ground: false,
            move_x: 0,
            move_y: 0,
            last_aim: vec2(1.0, 0.0),
            has_aim: false,
            events: Vec::new(),
            motion_particle: None,
            audio_cues: Vec::new(),
            was_ducking: false,
            dream_jump_sound: false,
            lift_speed: Vec2::ZERO,
            last_lift_speed: Vec2::ZERO,
            lift_timer: 0.0,
            max_fall: MAX_FALL,
            jump_grace: 0.0,
            auto_jump: false,
            auto_jump_timer: 0.0,
            var_jump_speed: 0.0,
            var_jump_timer: 0.0,
            force_move_x: 0,
            force_move_timer: 0.0,
            wall_slide_timer: WALL_SLIDE_TIME,
            wall_slide_dir: 0,
            wall_speed_timer: 0.0,
            wall_speed: 0.0,
            wall_boost_dir: 0,
            wall_boost_timer: 0.0,
            climb_no_move_timer: 0.0,
            last_climb_move: 0,
            climb_trigger_dir: 0,
            died_in: State::Normal,
            hop_solid: None,
            hop_wait_x: 0,
            hop_wait_speed: 0.0,
            dash_direction: Vec2::ZERO,
            dash_cooldown: 0.0,
            dash_refill_cooldown: 0.0,
            dash_attack: 0.0,
            dash_started_on_ground: false,
            dash_crouch: false,
            dash_can_turn: false,
            dash_choice: None,
            dash_second: false,
            dash_announced: true,
            before_dash_speed: Vec2::ZERO,
            booster: None,
            last_booster: None,
            boost_target: Vec2::ZERO,
            boost_red: false,
            squash_timer: 0.0,
            dream_block: None,
            dream_min_timer: 0.0,
            dream_jump: false,
            fly_transforming: false,
            fly_timer: 0.0,
            fly_speed_lerp: 0.0,
            fly_direction: Vec2::ZERO,
            fly_intro: None,
            no_wind_timer: 0.0,
            wind_direction: Vec2::ZERO,
            wind_timeout: 0.0,
            wind_moved_up: false,
            just_respawned: false,
            launch_target_x: None,
            launch_boost_timer: 0.0,
            launch_boost_speed: 0.0,
            summit_target_x: 0.0,
            bird: Vec2::ZERO,
            temple_shaft_middle: 0.0,
            held: None,
            carry_offset: Vec2::ZERO,
            lift: None,
            min_hold_timer: 0.0,
            glide_down: false,
            glider_boost: 0.0,
            glider_boost_direction: Vec2::ZERO,
            wall_boosting: false,
            low_friction_stop: 0.0,
            hiccup_timer: 0.0,
            respawn_timer: 0.0,
            play_footstep_on_land: 0.0,
            muffle_landing: false,
            walk_in_facing: Facing::Right,
            death: None,
        }
    }

    /// A player on the way back to `spawn` after a death.
    pub fn respawning(spawn: (i32, i32), inventory: Inventory) -> Player {
        Player {
            state: State::Respawn,
            respawn_timer: RESPAWN_TIME,
            just_respawned: true,
            ..Player::new(spawn, inventory)
        }
    }

    /// A player who flies up into a chapter and lands on `spawn`. They wait for
    /// half a second below the room, which ends at `bottom`.
    pub fn flying_in(spawn: (i32, i32), bottom: i32, inventory: Inventory) -> Player {
        Player {
            state: State::SummitLand,
            routine: Some(Routine::EntryWaiting {
                wait: 0.5,
                goal: spawn.1 - 8,
            }),
            ..Player::new((spawn.0, bottom + 16), inventory)
        }
    }

    /// A player who walks to `spawn` from outside the room, towards `facing`, as
    /// a chapter begins. Until their first update they stand at `spawn`, which
    /// is where the original has them while the room loads.
    pub fn walking_in(spawn: (i32, i32), facing: Facing, inventory: Inventory) -> Player {
        Player {
            state: State::WalkIn,
            routine: Some(Routine::WalkInStarted),
            walk_in_facing: facing,
            ..Player::new(spawn, inventory)
        }
    }

    /// A player who jumps in from below the room as a chapter begins, and lands at `spawn`.
    pub fn jumping_in(spawn: (i32, i32), inventory: Inventory) -> Player {
        Player {
            state: State::SummitLand,
            routine: Some(Routine::JumpInStarted),
            ..Player::new(spawn, inventory)
        }
    }

    /// A player who is asleep at `spawn` as a chapter begins, and wakes up.
    pub fn waking_up(spawn: (i32, i32), inventory: Inventory) -> Player {
        Player {
            state: State::WakeUp,
            routine: Some(Routine::WakeUpStarted),
            ..Player::new(spawn, inventory)
        }
    }

    /// Starts a new player with these assists on.
    pub fn with_assists(mut self, assists: Assists) -> Player {
        self.assists = assists;
        self.dashes = self.max_dashes();
        self
    }

    /// Changes the assists of a player in the middle of a room.
    pub fn set_assists(&mut self, assists: Assists) {
        self.assists = assists;
        self.dashes = self.dashes.min(self.max_dashes());
    }

    /// Sets the length of the coming ticks: [`DELTA`] times the speed of the
    /// game. Give [`PlayerInput::set_step`] the same. A freeze is not slowed.
    pub fn set_step(&mut self, seconds: f32) {
        self.step = seconds;
    }

    /// `rate * mult * step`, rounded once. The game's Mono runtime works out a
    /// whole expression in `f64` and rounds only what it stores or passes on, so
    /// rounding each part here would drift from it by a bit or so.
    fn per_tick(&self, rate: f32, mult: f64) -> f32 {
        (f64::from(rate) * mult * f64::from(self.step)) as f32
    }

    fn max_dashes(&self) -> i32 {
        match self.assists.dash_mode {
            DashMode::Normal => self.inventory.dashes,
            DashMode::Two | DashMode::Infinite => 2,
        }
    }

    /// Whether the controls move the player. While they do not, the level
    /// should not enforce the room bounds or move the camera.
    pub fn in_control(&self) -> bool {
        !matches!(
            self.state,
            State::Dummy
                | State::BirdDashTutorial
                | State::Frozen
                | State::Respawn
                | State::WalkIn
                | State::WakeUp
                | State::ThinkForABit
                | State::MoonJump
                | State::SummitLand
                | State::Dead
        )
    }

    /// Entity updates run from back to front. The landing and cassette
    /// coroutines change depth on their first turn and restore it on landing.
    pub(crate) fn updates_after_platforms(&self) -> bool {
        match self.state {
            State::Respawn | State::DreamDash => true,
            State::CassetteFlight => self.cassette_flight().is_some_and(|it| it.has_begun),
            State::SummitLand => !matches!(
                self.routine,
                Some(Routine::JumpInStarted | Routine::SummitArriving | Routine::SummitSettling(_))
            ),
            _ => false,
        }
    }

    /// Whether this is the jump of a chapter's beginning, and not a landing after a
    /// launch, which has the same state.
    pub fn is_jumping_in(&self) -> bool {
        matches!(
            self.routine,
            Some(
                Routine::JumpInStarted
                    | Routine::JumpInWaiting { .. }
                    | Routine::JumpInRising { .. }
                    | Routine::JumpInSlowing { .. }
                    | Routine::JumpInHanging { .. }
                    | Routine::JumpInFalling { .. }
            )
        )
    }

    /// These player routines choose the pose until they return control.
    pub(crate) fn scripted_animation(&self) -> Option<&'static str> {
        match self.routine {
            Some(Routine::SteppingTo(_)) => Some("walk"),
            _ if self.state == State::ThinkForABit => Some("idle"),
            Some(Routine::BirdDash(phase)) => Some(match phase {
                BirdDash::Started | BirdDash::Aiming | BirdDash::Dashing(_) => "dash",
                BirdDash::Falling | BirdDash::Catch => "fallFast",
                BirdDash::Holding(_) => "wallslide",
                BirdDash::Climbing => "climbUp",
                BirdDash::Jumping => "jumpFast",
                BirdDash::Walking(_) => "walk",
                BirdDash::Sliding => "tired",
            }),
            None if self.state == State::BirdDashTutorial => Some("tired"),
            Some(Routine::JumpInStarted | Routine::JumpInWaiting { .. } | Routine::EntryWaiting { .. }) => {
                Some("idle")
            }
            Some(
                Routine::JumpInRising { .. }
                | Routine::JumpInSlowing { .. }
                | Routine::JumpInHanging { .. }
                | Routine::EntryRising { .. }
                | Routine::EntrySlowing
                | Routine::EntryHanging(_),
            ) => Some("jumpSlow"),
            Some(Routine::JumpInFalling { .. } | Routine::EntryFalling) => Some("fallSlow"),
            Some(
                Routine::SummitArriving
                | Routine::SummitRising
                | Routine::SummitSlowing
                | Routine::SummitHanging(_),
            ) => Some("launch"),
            Some(Routine::SummitPausing(_) | Routine::SummitFalling | Routine::SummitSettling(_)) => {
                Some("launchRecover")
            }
            _ => None,
        }
    }

    /// Whether the player still sleeps in [`State::WakeUp`].
    pub fn is_asleep(&self) -> bool {
        matches!(
            self.routine,
            Some(Routine::WakeUpStarted | Routine::Sleeping(_))
        )
    }

    /// Whether the player takes the steps of [`State::WalkIn`], and does not
    /// just stand before or after them.
    pub fn is_walking_in(&self) -> bool {
        matches!(self.routine, Some(Routine::WalkingIn { .. }))
    }

    /// The object in the player's hands.
    pub fn holding(&self) -> Option<HoldableId> {
        self.held.map(|(id, _)| id)
    }

    fn holds_heavy(&self) -> bool {
        self.held.is_some_and(|(_, heavy)| heavy)
    }

    fn holds_glider(&self) -> bool {
        self.held.is_some_and(|(_, heavy)| !heavy)
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// The nearest whole pixel to [`Player::place`].
    pub fn position(&self) -> (i32, i32) {
        if self.fraction == Vec2::ZERO {
            return self.position;
        }
        let place = self.place();
        (
            place.x.round_ties_even() as i32,
            place.y.round_ties_even() as i32,
        )
    }

    /// The middle of the feet, including fractional scene and flight positions.
    pub fn place(&self) -> Vec2 {
        vec2(self.position.0 as f32, self.position.1 as f32) + self.fraction
    }

    /// Assigns Position directly, leaving the actor's movement remainder alone.
    pub(crate) fn set_place(&mut self, place: Vec2) {
        // Towards zero, which loses no bits.
        let whole = vec2(place.x.trunc(), place.y.trunc());
        self.position = (whole.x as i32, whole.y as i32);
        self.fraction = place - whole;
    }

    /// The position with the part of a pixel still to be moved.
    pub fn exact_position(&self) -> Vec2 {
        self.place() + self.remainder
    }

    /// Moves the player without collision, for room bounds and warps. The
    /// part of a pixel still to be moved stays.
    pub fn set_position(&mut self, position: (i32, i32)) {
        self.position = position;
        self.fraction = Vec2::ZERO;
    }

    /// The part of a pixel still to be moved, up to half a pixel each way.
    /// [`Player::exact_position`] rounds it, the more so the further into the
    /// map the player is, so a scene that takes over their movement should
    /// start from this.
    pub fn remainder(&self) -> Vec2 {
        self.remainder
    }

    /// Hands back the remainder of a scene that moved the player itself. The
    /// original moves the same player throughout, so theirs carries over. Goes
    /// with [`Player::set_position`], which leaves it alone as the original
    /// does.
    pub fn set_remainder(&mut self, remainder: Vec2) {
        self.remainder = remainder;
    }

    pub fn on_ground(&self) -> bool {
        self.on_ground
    }

    /// The original's public `Actor.OnGround()` query at the current collider.
    /// The cached [`Player::on_ground`] instead belongs to early physics, before
    /// this tick's state update and movement.
    pub fn touches_ground<W: World>(&self, world: &W) -> bool {
        ground_below(world, self.hitbox(), 1)
    }

    /// Whether a wall booster is carrying the player, for the conveyor's sound.
    ///
    /// As in the original, taking hold of a wall does not clear this: until
    /// the next update it still tells of the last wall. `Movers::carry_sound`
    /// allows for that.
    pub fn is_wall_boosting(&self) -> bool {
        self.state == State::Climb && self.wall_boosting
    }

    pub fn is_ducking(&self) -> bool {
        self.collider.shape == Shape::Ducking
    }

    fn set_ducking(&mut self, ducking: bool) {
        self.set_shape(if ducking {
            Shape::Ducking
        } else {
            Shape::Standing
        });
    }

    fn set_shape(&mut self, shape: Shape) {
        self.collider = Collider::body(shape);
        self.hurt_shape = shape;
    }

    pub fn is_tired(&self) -> bool {
        // A climb jump that may yet turn into a wall jump has not been paid
        // for in full.
        let owed = if self.wall_boost_timer > 0.0 {
            CLIMB_JUMP_COST
        } else {
            0.0
        };
        self.stamina + owed < TIRED_STAMINA
    }

    /// True during a dash and shortly after it, when it still breaks things.
    pub fn is_dash_attacking(&self) -> bool {
        self.dash_attack > 0.0 || self.state == State::RedDash
    }

    /// Whether a jump now would be one off a dream block, which sounds
    /// different.
    pub fn has_dream_jump(&self) -> bool {
        self.dream_jump
    }

    /// The seconds of flight left, once the opening has played.
    pub fn flight_time(&self) -> Option<f32> {
        (self.state == State::Fly && !self.fly_transforming).then_some(self.fly_timer)
    }

    pub fn dash_direction(&self) -> Vec2 {
        self.dash_direction
    }

    pub fn death(&self) -> Option<&Death> {
        self.death.as_ref()
    }

    /// Private movement values read by the original sprite code.
    pub fn render_motion(&self) -> (i32, i32) {
        (self.last_climb_move, self.wall_slide_dir)
    }

    /// How far the respawn has run, from 0 to 1.
    pub fn respawn_progress(&self) -> f32 {
        1.0 - self.respawn_timer.max(0.0) / RESPAWN_TIME
    }

    pub(crate) fn take_cues(&mut self) -> Vec<Cue> {
        std::mem::take(&mut self.audio_cues)
    }

    pub(crate) fn jump_sound(&self) -> &'static str {
        if self.dream_jump_sound {
            "jump_dreamblock"
        } else {
            "jump"
        }
    }

    fn note_jump(&mut self) {
        use crate::runtime::calc::length_squared;
        self.dream_jump_sound = self.dream_jump;
        if length_squared(self.lift_boost()) >= 10000.0 && length_squared(self.speed) >= 48400.0 {
            self.audio_cues
                .push(Cue::Player("event:/char/madeline/jump_assisted"));
        }
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        // Headless callers only consume gameplay events.
        self.audio_cues.clear();
        std::mem::take(&mut self.events)
    }

    /// Whether a landing now plays a footstep rather than the landing sound.
    pub fn landing_plays_footstep(&self) -> bool {
        self.play_footstep_on_land > 0.0
    }

    /// Whether the next landing with a platform is silent.
    pub fn landing_is_muffled(&self) -> bool {
        self.muffle_landing
    }

    /// What the landing sound block in `OnCollideV` clears: the climb-hop
    /// timer always, and the muffled landing once a platform was found.
    pub fn after_landing(&mut self, platform: bool) {
        self.play_footstep_on_land = 0.0;
        if platform {
            self.muffle_landing = false;
        }
    }

    /// The area that touches solids.
    pub fn hitbox(&self) -> Rect {
        self.area_of(self.collider)
    }

    /// The area that touches hazards, springs and pickups.
    pub fn hurtbox(&self) -> Rect {
        self.area_of(self.hurt_collider())
    }

    fn hurt_collider(&self) -> Collider {
        Collider {
            shape: self.hurt_shape,
            hurt: true,
        }
    }

    /// Runs what a hazard, spring or pickup does on touch. The original swaps
    /// in the hurtbox for that, which moves [`Player::center`] and so the
    /// direction of a throw.
    pub fn touch<T>(&mut self, action: impl FnOnce(&mut Player) -> T) -> T {
        let was = self.collider;
        self.collider = self.hurt_collider();
        let result = action(self);
        // The hurtbox may have changed, so this is not always a restore.
        if self.collider == self.hurt_collider() {
            self.collider = was;
        }
        result
    }

    /// Between pixels, a collider reaches into every pixel it touches.
    fn area_of(&self, collider: Collider) -> Rect {
        let area = collider.area(self.position);
        let Vec2 { x, y } = self.fraction;
        Rect::new(
            area.x - i32::from(x < 0.0),
            area.y - i32::from(y < 0.0),
            area.width + i32::from(x != 0.0),
            area.height + i32::from(y != 0.0),
        )
    }

    pub fn center(&self) -> Vec2 {
        let area = self.collider.area((0, 0));
        self.place() + vec2(0.0, area.y as f32 + area.height as f32 / 2.0)
    }

    fn area_as(&self, shape: Shape) -> Rect {
        self.area_of(Collider::body(shape))
    }

    // The tick

    pub fn update<W: World>(&mut self, world: &mut W, input: &mut PlayerInput) {
        self.motion_particle = None;
        if let Some(death) = &mut self.death {
            death.update(&mut self.events, self.step);
            return self.drop_held(world);
        }
        if self.assists.infinite_stamina {
            self.stamina = MAX_STAMINA;
        }
        self.climb_trigger_dir = 0;
        if self.assists.hiccups {
            self.update_hiccups(world);
        }
        count_down(&mut self.glider_boost, self.step);
        count_down(&mut self.low_friction_stop, self.step);
        count_down(&mut self.play_footstep_on_land, self.step);
        if self.launch_boost_timer > 0.0 {
            if input.move_x() == sign(self.launch_boost_speed) {
                self.speed.x = self.launch_boost_speed;
                self.launch_boost_timer = 0.0;
            } else {
                self.launch_boost_timer -= self.step;
            }
        }
        // Player.Update samples speed before the state machine moves the player.
        self.idle_timer += self.step;
        if self.speed != Vec2::ZERO {
            self.idle_timer = 0.0;
            self.just_respawned = false;
        }
        self.on_ground =
            self.state != State::DreamDash && self.speed.y >= 0.0 && self.ground_below(world, 1);
        self.update_timers(world);
        self.update_move_x(world, input);

        if let Some(facing) = Facing::from_sign(self.move_x)
            && !matches!(
                self.state,
                State::Climb
                    | State::RedDash
                    | State::Squash
                    | State::Pickup
                    | State::SummitLand
                    | State::Dummy
                    | State::BirdDashTutorial
                    | State::Frozen
                    | State::Respawn
                    | State::WalkIn
                    | State::WakeUp
                    | State::ThinkForABit
                    | State::MoonJump
            )
        {
            self.facing = facing;
        }
        self.last_aim = self.dash_aim(input);
        self.has_aim = input.aim() != Vec2::ZERO;
        self.update_retained_speed(world);
        count_down(&mut self.min_hold_timer, self.step);

        self.update_state(world, input);
        if self.state == State::Dead {
            return;
        }
        self.update_lift_speed();
        self.move_by_speed(world);
        self.update_swim_state(world);
        if self.state != State::Fly {
            self.fly_intro = None;
        }
        self.update_carry(world);
        self.was_on_ground = self.on_ground;
        if self.is_ducking() && !self.was_ducking {
            self.audio_cues
                .push(Cue::Player("event:/char/madeline/duck"));
        }
        self.was_ducking = self.is_ducking();
        self.wind_moved_up = false;
    }

    fn update_timers<W: World>(&mut self, world: &W) {
        if self.wall_slide_dir != 0 {
            self.wall_slide_timer = (self.wall_slide_timer - self.step).max(0.0);
            self.wall_slide_dir = 0;
        }
        if self.wall_boost_timer > 0.0 {
            self.wall_boost_timer -= self.step;
            // Reads the direction of the tick before. A climb jump followed by
            // a push away becomes a wall jump, and gives its stamina back.
            if self.move_x == self.wall_boost_dir {
                self.speed.x = WALL_JUMP_H_SPEED * self.move_x as f32;
                self.stamina += CLIMB_JUMP_COST;
                self.wall_boost_timer = 0.0;
            }
        }
        if self.on_ground && self.state != State::Climb {
            self.auto_jump = false;
            self.stamina = MAX_STAMINA;
            self.wall_slide_timer = WALL_SLIDE_TIME;
        }
        count_down(&mut self.dash_attack, self.step);
        if self.on_ground {
            self.dream_jump = false;
            self.jump_grace = JUMP_GRACE_TIME;
        } else {
            count_down(&mut self.jump_grace, self.step);
        }
        count_down(&mut self.dash_cooldown, self.step);
        if self.dash_refill_cooldown > 0.0 {
            self.dash_refill_cooldown -= self.step;
        } else if self.assists.dash_mode == DashMode::Infinite {
            self.refill_dash();
        } else if self.inventory.refills {
            let below = self.hitbox().offset(0, 1);
            let refill = self.state == State::Swim
                || self.on_ground
                    && (world.refills_dash(below) || world.jump_through_below(self.hitbox(), 1))
                    && (self.assists.invincible || !world.spikes_in(self.hitbox(), None));
            if refill {
                self.refill_dash();
            }
        }
        count_down(&mut self.var_jump_timer, self.step);
        count_down(&mut self.no_wind_timer, self.step);
        count_down(&mut self.wind_timeout, self.step);
        if self.auto_jump_timer > 0.0 {
            if self.auto_jump {
                self.auto_jump_timer -= self.step;
                if self.auto_jump_timer <= 0.0 {
                    self.auto_jump = false;
                }
            } else {
                self.auto_jump_timer = 0.0;
            }
        }
    }

    fn update_move_x<W: World>(&mut self, world: &mut W, input: &PlayerInput) {
        if self.force_move_timer > 0.0 {
            self.force_move_timer -= self.step;
            self.move_x = self.force_move_x;
        } else {
            self.move_x = input.move_x();
            self.hop_solid = None;
        }
        self.move_y = input.move_y();
        // A hop onto a moving solid follows it.
        if let Some((id, was)) = self.hop_solid {
            self.hop_solid = world.solid(id).map(|solid| (id, solid.position));
            if let Some((_, now)) = self.hop_solid
                && now != was
            {
                self.step_h(world, now.0 - was.0, OnHit::Ignore);
                self.step_v(world, now.1 - was.1, OnHit::Ignore);
            }
        }
    }

    /// Gives back speed lost to a wall that the player has since cleared.
    fn update_retained_speed<W: World>(&mut self, world: &W) {
        if self.wall_speed_timer > 0.0 {
            let direction = sign(self.wall_speed);
            if sign(self.speed.x) == -direction {
                self.wall_speed_timer = 0.0;
            } else if !self.hits(world, direction, 0) {
                self.speed.x = self.wall_speed;
                self.wall_speed_timer = 0.0;
            } else {
                self.wall_speed_timer -= self.step;
            }
        }
        if self.hop_wait_x != 0 {
            if sign(self.speed.x) == -self.hop_wait_x || self.speed.y > 0.0 {
                self.hop_wait_x = 0;
            } else if !self.hits(world, self.hop_wait_x, 0) {
                self.low_friction_stop = LOW_FRICTION_STOP_TIME;
                self.speed.x = self.hop_wait_speed;
                self.hop_wait_x = 0;
            }
        }
    }

    fn update_lift_speed(&mut self) {
        self.lift_speed = Vec2::ZERO;
        if self.lift_timer > 0.0 {
            self.lift_timer -= self.step;
            if self.lift_timer <= 0.0 {
                self.last_lift_speed = Vec2::ZERO;
            }
        }
    }

    fn move_by_speed<W: World>(&mut self, world: &mut W) {
        // Rising through a jump-through platform gets a small lift.
        if !self.on_ground
            && self.speed.y <= 0.0
            && (self.state != State::Climb || self.last_climb_move == -1)
            && !world.jump_throughs_in(self.hitbox()).is_empty()
            && !world.ledge_blocked_for(
                self.hitbox().offset(0, -2),
                self.collider.at(self.place()),
                self.facing,
            )
        {
            self.move_v(world, JUMP_THROUGH_ASSIST_SPEED * self.step, OnHit::Ignore);
        }
        // A level dash just above the floor snaps down to it.
        if !self.on_ground
            && self.is_dash_attacking()
            && self.dash_direction.y == 0.0
            && self.ground_below(world, DASH_FLOOR_SNAP)
            && !self.dash_correct_blocked(world, 0, DASH_FLOOR_SNAP)
        {
            self.step_v(world, DASH_FLOOR_SNAP, OnHit::Ignore);
        }
        if self.speed.y > 0.0
            && self.can_unduck(world)
            && self.collider != Collider::body(Shape::Flying)
            && !self.on_ground
            && self.jump_grace <= 0.0
        {
            self.set_ducking(false);
        }
        // A dream dash moves itself, and either move can start one.
        if self.state != State::DreamDash {
            self.move_h(world, self.speed.x * self.step, OnHit::Collide);
        }
        if self.state != State::DreamDash {
            self.move_v(world, self.speed.y * self.step, OnHit::Collide);
        }
    }

    /// The end of each step, after the player has moved. A scene that lets them go
    /// in the middle of a step calls this, too, and leaves the rest out.
    pub(crate) fn update_swim_state<W: World>(&mut self, world: &mut W) {
        match self.state {
            State::Swim if self.speed.y < 0.0 && self.speed.y >= SWIM_MAX_RISE => {
                // Floating up must not lift the player out of the water.
                while !self.in_water(world) {
                    self.speed.y = 0.0;
                    if self.step_v(world, 1, OnHit::Ignore) {
                        break;
                    }
                }
            }
            State::Normal if self.in_water(world) => self.set_state(world, State::Swim),
            State::Climb if self.in_water(world) => {
                // A climber near the surface is held above it.
                if let Some(water) = world.water_in(self.hitbox())
                    && self.center().y < water.y as f32 + water.height as f32 / 2.0
                {
                    while self.in_water(world) && !self.step_v(world, -1, OnHit::Ignore) {}
                }
                if self.in_water(world) {
                    self.set_state(world, State::Swim);
                }
            }
            _ => {}
        }
    }

    // The state machine

    fn update_state<W: World>(&mut self, world: &mut W, input: &mut PlayerInput) {
        self.advance_fly_intro(world);
        if let Some(flight) = &mut self.cassette_flight {
            flight.follows = false;
        }
        let mut lift = self.lift;
        let next = match self.state {
            State::Normal => self.update_normal(world, input),
            State::Climb => self.update_climb(world, input),
            State::Dash => self.update_dash(world, input),
            State::Swim => self.update_swim(world, input),
            State::Launch => self.update_launch(world, input),
            State::Boost => self.update_boost(world, input),
            State::RedDash => self.update_red_dash(world, input),
            State::Squash => self.update_squash(world, input),
            State::DreamDash => self.update_dream_dash(world, input),
            State::Fly => self.update_fly(world, input),
            State::SummitLaunch => self.update_summit_launch(world),
            State::BirdFling => self.update_bird_fling(world),
            State::TempleFall => self.update_temple_fall(),
            State::Attract => self.update_attract(world),
            State::Dummy => {
                self.update_dummy(world, input);
                self.dummy_animation_speed = self.speed;
                State::Dummy
            }
            State::Pickup
            | State::SummitLand
            | State::BirdDashTutorial
            | State::Frozen
            | State::CassetteFlight
            | State::WalkIn
            | State::WakeUp
            | State::ThinkForABit
            | State::MoonJump => self.state,
            State::Respawn => {
                self.respawn_timer -= self.step;
                if self.respawn_timer <= 0.0 {
                    State::Normal
                } else {
                    State::Respawn
                }
            }
            State::Dead => State::Dead,
        };
        self.set_state(world, next);
        if let Some(routine) = self.routine {
            self.advance_routine(world, input, routine);
        }
        // A lift that something cut short still runs to its end. If the player
        // has just started another, that one takes over from the next tick.
        if let Some(old) = &mut lift {
            self.carry_offset = old.advance(self.step);
        }
        self.lift = match self.lift {
            Some(lift) if lift.new => Some(Lift { new: false, ..lift }),
            _ => lift.filter(|old| old.left > 0.0),
        };
    }

    /// Leaves the current state and enters `next`. Re-entering a state does
    /// nothing, and nothing leads out of [`State::Dead`].
    fn set_state<W: World>(&mut self, world: &mut W, next: State) {
        if self.state == next || self.state == State::Dead {
            return;
        }
        self.enter_state(world, next);
    }

    fn enter_state<W: World>(&mut self, world: &mut W, next: State) {
        let previous = std::mem::replace(&mut self.state, next);
        self.routine = None;
        match previous {
            State::Normal => {
                self.wall_boost_timer = 0.0;
                self.wall_speed_timer = 0.0;
                self.hop_wait_x = 0;
            }
            State::Climb => self.wall_speed_timer = 0.0,
            State::Dash => {
                self.announce_dash(world);
                self.dash_crouch = false;
            }
            State::Boost => self.end_boost(world),
            State::RedDash => self.announce_dash(world),
            State::DreamDash => self.end_dream_dash(world),
            State::Fly => self.end_fly(world),
            State::CassetteFlight => {
                self.set_position(self.position());
                self.cassette_flight = None;
            }
            _ => {}
        }
        match next {
            State::Normal => self.max_fall = MAX_FALL,
            State::Attract => self.speed = Vec2::ZERO,
            State::WakeUp => self.routine = Some(Routine::WakeUpStarted),
            State::ThinkForABit => self.routine = Some(Routine::ThinkingStarted),
            State::Dummy => {
                self.dummy_moving = false;
                self.dummy_gravity = true;
                self.dummy_animation = None;
            }
            State::Climb => self.begin_climb(world),
            State::Dash | State::BirdDashTutorial => self.begin_dash(world),
            State::Swim => {
                if self.speed.y > 0.0 {
                    self.speed.y *= SWIM_Y_SPEED_MULT;
                }
                self.stamina = MAX_STAMINA;
            }
            State::Boost => {
                self.refill_dash();
                self.stamina = MAX_STAMINA;
                self.drop_held(world);
                self.routine = Some(Routine::BoostStarted);
            }
            State::RedDash => self.begin_red_dash(world),
            State::Squash => self.squash_timer = SQUASH_NO_MOVE_TIME,
            State::DreamDash => {
                self.speed = self.dash_direction * DREAM_DASH_SPEED;
                self.dream_min_timer = DREAM_DASH_MIN_TIME;
                self.stamina = MAX_STAMINA;
                self.dream_jump = false;
            }
            State::Fly => self.begin_fly(),
            State::Pickup => self.routine = Some(Routine::PickupStarted),
            State::SummitLaunch => {
                self.wall_boost_timer = 0.0;
                self.speed = SUMMIT_LAUNCH_SPEED;
            }
            State::SummitLand => self.routine = Some(Routine::SummitArriving),
            State::BirdFling => {
                self.refill_dash();
                self.stamina = MAX_STAMINA;
            }
            State::TempleFall => self.routine = Some(Routine::TempleFalling(TempleFall::Started)),
            State::CassetteFlight => self.routine = Some(Routine::CassetteStarted),
            _ => {}
        }
    }

    /// Runs the timed part of a state, after its update.
    fn advance_routine<W: World>(&mut self, world: &mut W, input: &PlayerInput, routine: Routine) {
        self.routine = match routine {
            // The aim is read one tick late, so the freeze that opens a dash
            // leaves time to change it.
            Routine::DashStarted(scripted) => Some(Routine::DashAiming(scripted)),
            Routine::DashAiming(scripted) => {
                self.launch_dash(world, scripted.unwrap_or(self.last_aim), input.grab)
            }
            Routine::Dashing { wait, swap_cancel } if wait > 0.0 => Some(Routine::Dashing {
                wait: wait - self.step,
                swap_cancel,
            }),
            Routine::Dashing { swap_cancel, .. } => return self.finish_dash(world, swap_cancel),
            Routine::BoostStarted => Some(Routine::Boosting(BOOST_TIME)),
            Routine::Boosting(wait) if wait > 0.0 => Some(Routine::Boosting(wait - self.step)),
            Routine::Boosting(_) => {
                let dash = self.boost_dash();
                return self.set_state(world, dash);
            }
            Routine::RedDashStarted => Some(Routine::RedDashAiming),
            Routine::RedDashAiming => {
                self.launch_red_dash(world);
                None
            }
            Routine::FlyIntro if self.fly_intro.is_some() || self.speed != Vec2::ZERO => {
                Some(Routine::FlyIntro)
            }
            Routine::FlyIntro => Some(Routine::FlyPause(FLY_INTRO_PAUSE)),
            Routine::FlyPause(wait) if wait > 0.0 => Some(Routine::FlyPause(wait - self.step)),
            Routine::FlyPause(_) => {
                self.launch_fly(input);
                None
            }
            Routine::PickupStarted => {
                self.audio_cues
                    .push(Cue::Player("event:/char/madeline/crystaltheo_lift"));
                if self.holds_glider()
                    && ((self.glider_boost - 0.16 > 0.0 && self.glider_boost_direction.y < 0.0)
                        || (self.speed.length() > 180.0 && self.speed.y <= 0.0))
                {
                    self.audio_cues.push(Cue::AtFeet(
                        "event:/new_content/game/10_farewell/glider_platform_dissipate",
                    ));
                }
                let (speed, var_jump) = (self.speed, self.var_jump_timer);
                self.speed = Vec2::ZERO;
                self.lift = Some(Lift {
                    from: self.carry_offset,
                    left: PICKUP_TIME,
                    new: true,
                });
                Some(Routine::Lifting { speed, var_jump })
            }
            Routine::Lifting { .. } if self.lift.is_some() => Some(routine),
            Routine::Lifting { speed, var_jump } => Some(Routine::Lifted { speed, var_jump }),
            Routine::Lifted { speed, var_jump } => {
                return self.finish_pickup(world, input, speed, var_jump);
            }
            Routine::EntryWaiting { wait, goal } if wait > 0.0 => Some(Routine::EntryWaiting {
                wait: wait - self.step,
                goal,
            }),
            Routine::EntryWaiting { goal, .. } | Routine::EntryRising { goal }
                if self.position.1 > goal =>
            {
                self.position.1 -= 2;
                Some(Routine::EntryRising { goal })
            }
            Routine::EntryWaiting { .. } | Routine::EntryRising { .. } => {
                self.speed.y = -100.0;
                self.fall_onto_summit();
                Some(Routine::EntrySlowing)
            }
            Routine::EntrySlowing if self.speed.y < 0.0 => {
                self.fall_onto_summit();
                Some(Routine::EntrySlowing)
            }
            Routine::EntrySlowing => {
                self.speed.y = 0.0;
                Some(Routine::EntryHanging(0.1))
            }
            Routine::EntryHanging(wait) if wait > 0.0 => {
                Some(Routine::EntryHanging(wait - self.step))
            }
            Routine::EntryHanging(_) | Routine::EntryFalling if !self.on_ground => {
                self.fall_onto_summit();
                Some(Routine::EntryFalling)
            }
            Routine::EntryHanging(_) | Routine::EntryFalling => {
                return self.set_state(world, State::Normal);
            }
            Routine::SummitArriving => {
                self.facing = Facing::Right;
                let column = (self.position.0 as f32 / 8.0).round_ties_even() * 8.0;
                self.move_h(world, column - self.exact_position().x, OnHit::Ignore);
                Some(self.rise_from_summit(world))
            }
            Routine::SummitRising => Some(self.rise_from_summit(world)),
            Routine::SummitSlowing => Some(self.slow_summit_rise()),
            Routine::SummitHanging(wait) if wait > 0.0 => {
                Some(Routine::SummitHanging(wait - self.step))
            }
            Routine::SummitHanging(_) => {
                self.audio_cues
                    .push(Cue::Player("event:/char/madeline/summit_areastart"));
                Some(Routine::SummitPausing(0.1))
            }
            Routine::SummitPausing(wait) if wait > 0.0 => {
                Some(Routine::SummitPausing(wait - self.step))
            }
            Routine::SummitPausing(_) | Routine::SummitFalling if !self.on_ground => {
                self.fall_onto_summit();
                Some(Routine::SummitFalling)
            }
            Routine::SummitPausing(_) | Routine::SummitFalling => {
                self.motion_particle = Some(MotionParticle::SummitLand);
                Some(Routine::SummitSettling(0.35))
            }
            Routine::SummitSettling(wait) if wait > 0.0 => {
                Some(Routine::SummitSettling(wait - self.step))
            }
            Routine::SummitSettling(_) => return self.set_state(world, State::Normal),
            Routine::WalkInStarted => {
                let (to, bounds) = (self.position, world.bounds());
                self.position.0 = match self.walk_in_facing {
                    Facing::Right => bounds.x - WALK_IN_FROM,
                    Facing::Left => bounds.right() + WALK_IN_FROM,
                };
                self.facing = self.walk_in_facing;
                let wait = WALK_IN_WAIT_TIME;
                Some(Routine::WalkInWaiting { to, wait })
            }
            Routine::WalkInWaiting { to, wait } if wait > 0.0 => Some(Routine::WalkInWaiting {
                to,
                wait: wait - self.step,
            }),
            Routine::WalkInWaiting { to, .. } | Routine::WalkingIn { to } => {
                Some(self.walk_in(world, to))
            }
            Routine::WalkInResting(wait) if wait > 0.0 => {
                Some(Routine::WalkInResting(wait - self.step))
            }
            Routine::WalkInResting(_) => return self.set_state(world, State::Normal),
            Routine::JumpInStarted => {
                let to = self.position;
                self.position.1 = world.bounds().bottom() + JUMP_IN_FROM;
                self.facing = Facing::Right;
                let wait = JUMP_IN_WAIT_TIME;
                Some(Routine::JumpInWaiting { to, wait })
            }
            Routine::JumpInWaiting { to, wait } if wait > 0.0 => Some(Routine::JumpInWaiting {
                to,
                wait: wait - self.step,
            }),
            Routine::JumpInWaiting { to, .. } => {
                let y = self.position.1 as f32;
                Some(self.jump_in(to, y))
            }
            Routine::JumpInRising { to, y } => Some(self.jump_in(to, y)),
            Routine::JumpInSlowing { to } => Some(self.slow_jump_in(to)),
            Routine::JumpInHanging { to, wait } if wait > 0.0 => Some(Routine::JumpInHanging {
                to,
                wait: wait - self.step,
            }),
            Routine::JumpInHanging { to, .. } | Routine::JumpInFalling { to } => {
                if self.on_ground {
                    self.set_position(to);
                    return self.set_state(world, State::Normal);
                }
                self.pull_jump_in();
                Some(Routine::JumpInFalling { to })
            }
            Routine::ThinkingStarted => {
                self.events.push(Event::LookAround);
                Some(Routine::BeforeStep(0.1))
            }
            Routine::BeforeStep(wait) if wait > 0.0 => Some(Routine::BeforeStep(wait - self.step)),
            Routine::BeforeStep(_) => {
                let target = self.position.0 + 8;
                self.move_h(world, 32.0 * self.step, OnHit::Ignore);
                Some(Routine::SteppingTo(target))
            }
            Routine::SteppingTo(target) if self.position.0 < target => {
                self.move_h(world, 32.0 * self.step, OnHit::Ignore);
                Some(Routine::SteppingTo(target))
            }
            Routine::SteppingTo(_) => Some(Routine::BeforeLookingLeft(0.3)),
            Routine::BeforeLookingLeft(wait) if wait > 0.0 => {
                Some(Routine::BeforeLookingLeft(wait - self.step))
            }
            Routine::BeforeLookingLeft(_) => {
                self.facing = Facing::Left;
                Some(Routine::LookingLeft(0.8))
            }
            Routine::LookingLeft(wait) if wait > 0.0 => Some(Routine::LookingLeft(wait - self.step)),
            Routine::LookingLeft(_) => {
                self.facing = Facing::Right;
                Some(Routine::WalkInResting(0.1))
            }
            Routine::WakeUpStarted => Some(Routine::Sleeping(SLEEP_TIME)),
            Routine::Sleeping(wait) if wait > 0.0 => Some(Routine::Sleeping(wait - self.step)),
            Routine::Sleeping(_) => Some(Routine::WakingUp(WAKE_UP_TIME)),
            Routine::WakingUp(wait) if wait > 0.0 => Some(Routine::WakingUp(wait - self.step)),
            Routine::WakingUp(_) => Some(Routine::WalkInResting(WAKE_UP_REST_TIME)),
            Routine::TempleFalling(phase) => self.advance_temple_fall(world, phase),
            Routine::BirdDash(phase) => self.advance_bird_dash(world, phase).map(Routine::BirdDash),
            Routine::CassetteStarted => {
                if let Some(flight) = &mut self.cassette_flight {
                    flight.has_begun = true;
                }
                Some(Routine::CassetteWaiting(CASSETTE_WAIT_TIME))
            }
            Routine::CassetteWaiting(wait) if wait > 0.0 => {
                Some(Routine::CassetteWaiting(wait - self.step))
            }
            Routine::CassetteWaiting(_) | Routine::CassetteFlying => Some(self.follow_curve()),
            Routine::CassetteLanding(wait) if wait > 0.0 => {
                Some(Routine::CassetteLanding(wait - self.step))
            }
            Routine::CassetteLanding(_) => return self.set_state(world, State::Normal),
        };
    }

    fn update_normal<W: World>(&mut self, world: &mut W, input: &mut PlayerInput) -> State {
        // Walking off a rising platform keeps its lift.
        let lift = self.lift_boost();
        if lift.y < 0.0 && self.was_on_ground && !self.on_ground && self.speed.y >= 0.0 {
            self.speed.y = lift.y;
        }
        if self.held.is_some() {
            self.update_hold(world, input);
        } else {
            if input.grab && !self.is_tired() && !self.is_ducking() {
                if self.pick_up(world) {
                    return State::Pickup;
                }
                if self.try_grab(world, input) {
                    // A bounce out of flight can leave the flying hitbox in place.
                    self.set_ducking(false);
                    return State::Climb;
                }
            }
            if self.can_dash(world, input) {
                self.speed += self.lift_boost();
                return self.start_dash(input);
            }
            self.update_duck(world, input);
        }
        self.update_run(world);
        self.update_fall(world, input);

        if self.var_jump_timer > 0.0 {
            if self.auto_jump || input.jump.held {
                self.speed.y = self.speed.y.min(self.var_jump_speed);
            } else {
                self.var_jump_timer = 0.0;
            }
        }
        if input.jump.pressed() && !input.talking {
            if self.jump_grace > 0.0 {
                self.jump(input);
            } else if self.can_unduck(world)
                && !self.jump_off_walls(world, input)
                && world.water_in(self.hitbox().offset(0, 2)).is_some()
            {
                self.jump(input);
            }
        }
        State::Normal
    }

    /// Grabs the wall ahead, or one whose foot is up to two pixels higher.
    fn try_grab<W: World>(&mut self, world: &mut W, input: &PlayerInput) -> bool {
        let facing = self.facing.sign();
        if self.speed.y < 0.0 || sign(self.speed.x) == -facing {
            return false;
        }
        if self.climb_check(world, facing, 0) {
            if !self.assists.no_grabbing {
                return true;
            }
            self.set_ducking(false);
            self.climb_trigger_dir = facing;
        }
        if !self.assists.no_grabbing && input.move_y() < 1 && world.wind().y <= 0.0 {
            for up in 1..=CLIMB_UP_CHECK {
                if !self.hits(world, 0, -up) && self.climb_check(world, facing, -up) {
                    self.step_v(world, -up, OnHit::Ignore);
                    return true;
                }
            }
        }
        false
    }

    fn update_duck<W: World>(&mut self, world: &mut W, input: &PlayerInput) {
        if !self.is_ducking() {
            if self.on_ground && input.move_y() == 1 && self.speed.y >= 0.0 {
                self.set_ducking(true);
            }
        } else if self.on_ground && input.move_y() != 1 {
            if self.can_unduck(world) {
                self.set_ducking(false);
            } else if self.speed.x == 0.0 {
                // Slide out from under a low ceiling whose edge is close.
                for distance in (1..=DUCK_CORRECT_CHECK).rev() {
                    let standing = self.area_as(Shape::Standing);
                    if world.solid_in(standing.offset(distance, 0)).is_none() {
                        self.move_h(world, DUCK_CORRECT_SLIDE * self.step, OnHit::Ignore);
                        break;
                    }
                    if world.solid_in(standing.offset(-distance, 0)).is_none() {
                        self.move_h(world, -DUCK_CORRECT_SLIDE * self.step, OnHit::Ignore);
                        break;
                    }
                }
            }
        }
    }

    fn update_run<W: World>(&mut self, world: &W) {
        if self.is_ducking() && self.on_ground {
            self.speed.x = approach(self.speed.x, 0.0, DUCK_FRICTION * self.step);
            return;
        }
        let mut mult = match self.on_ground {
            true if world.cold() => COLD_MULT,
            true => 1.0,
            false => AIR_MULT,
        };
        if self.assists.low_friction && self.low_friction_stop <= 0.0 {
            mult *= if self.on_ground { 0.35 } else { 0.5 };
        }
        let mut max = MAX_RUN;
        if self.holds_heavy() {
            max = HOLD_RUN;
        } else if self.holds_glider() && !self.on_ground {
            max = GLIDE_RUN;
            mult *= 0.5;
        }
        if world.space() {
            max *= SPACE_MULT;
        }
        // Speed above the run speed bleeds off slowly while it is held.
        let too_fast = self.speed.x.abs() > max && sign(self.speed.x) == self.move_x;
        let rate = if too_fast { RUN_REDUCE } else { RUN_ACCEL };
        self.speed.x = approach(
            self.speed.x,
            max * self.move_x as f32,
            self.per_tick(rate, mult.into()),
        );
    }

    fn update_fall<W: World>(&mut self, world: &W, input: &PlayerInput) {
        let space = if world.space() { SPACE_MULT } else { 1.0 };
        let slow = MAX_FALL * space;
        let glides = self.holds_glider();
        // A wall jump leaves the glider no lift for a moment.
        let steers = glides && self.force_move_timer <= 0.0;
        let target = if steers {
            match (input.steer_y(), self.wind_moved_up) {
                (1, _) => 120.0,
                (-1, true) => -32.0,
                (-1, false) => 24.0,
                (_, true) => 0.0,
                (_, false) => 40.0,
            }
        } else if input.move_y() == 1 && self.speed.y >= slow {
            FAST_MAX_FALL * space
        } else {
            slow
        };
        self.max_fall = approach(self.max_fall, target, FAST_MAX_ACCEL * self.step);
        if self.on_ground {
            return;
        }
        if glides {
            self.glide_down = input.move_y() == 1;
        }

        let mut max = self.max_fall;
        let facing = self.facing.sign();
        let holds_wall = self.move_x == facing || (self.move_x == 0 && input.grab);
        if holds_wall && input.move_y() != 1 {
            if self.speed.y >= 0.0
                && self.wall_slide_timer > 0.0
                && self.held.is_none()
                && self.within_climb_bounds(world, facing)
                && self.hits(world, facing, 0)
                && !world.unclimbable_in(self.hitbox().offset(facing, 0), true)
                && self.can_unduck(world)
            {
                self.set_ducking(false);
                self.wall_slide_dir = facing;
            }
            if self.wall_slide_dir != 0 {
                if input.grab {
                    self.climb_trigger_dir = self.wall_slide_dir;
                }
                let wall = self.hitbox().offset(self.wall_slide_dir, 0);
                if self.wall_slide_timer > WALL_SLIDE_TIME / 2.0
                    && world.unclimbable_in(wall, false)
                {
                    self.wall_slide_timer = WALL_SLIDE_TIME / 2.0;
                }
                let left = f64::from(self.wall_slide_timer / WALL_SLIDE_TIME);
                if left > f64::from(0.65_f32) {
                    self.motion_particle = Some(MotionParticle::Slide);
                }
                let slowed = f64::from(MAX_FALL - WALL_SLIDE_START_MAX) * left;
                max = (f64::from(MAX_FALL) - slowed) as f32;
            }
        }
        // Holding jump gives the top of the arc half gravity.
        let at_peak = self.speed.y.abs() < HALF_GRAVITY_THRESHOLD;
        let peak = if at_peak && (input.jump.held || self.auto_jump) {
            0.5
        } else {
            1.0
        };
        let glide = if steers { 0.5 } else { 1.0 };
        self.speed.y = approach(
            self.speed.y,
            max,
            self.per_tick(GRAVITY, peak * glide * f64::from(space)),
        );
    }

    fn begin_climb<W: World>(&mut self, world: &W) {
        self.auto_jump = false;
        self.speed.x = 0.0;
        self.speed.y *= CLIMB_GRAB_Y_MULT;
        self.wall_slide_timer = WALL_SLIDE_TIME;
        self.climb_no_move_timer = CLIMB_NO_MOVE_TIME;
        self.wall_boost_timer = 0.0;
        self.last_climb_move = 0;
        for _ in 0..CLIMB_CHECK {
            if self.hits(world, self.facing.sign(), 0) {
                break;
            }
            self.position.0 += self.facing.sign();
        }
        self.events.push(Event::Grabbed);
    }

    fn update_climb<W: World>(&mut self, world: &mut W, input: &mut PlayerInput) -> State {
        let facing = self.facing.sign();
        self.climb_no_move_timer -= self.step;
        if self.on_ground {
            self.stamina = MAX_STAMINA;
        }
        if input.jump.pressed() && self.can_unduck(world) {
            if self.move_x == -facing {
                self.wall_jump(world, input, -facing);
            } else {
                self.climb_jump(input);
            }
            return State::Normal;
        }
        if self.can_dash(world, input) {
            self.speed += self.lift_boost();
            return self.start_dash(input);
        }
        if !input.grab {
            self.speed += self.lift_boost();
            self.events.push(Event::LetGo);
            return State::Normal;
        }
        if !self.hits(world, facing, 0) {
            // Climbed past the top, or the wall has gone.
            if self.speed.y < 0.0 {
                if self.wall_boosting {
                    self.speed += self.lift_boost();
                    self.events.push(Event::LetGo);
                } else {
                    self.climb_hop(world);
                }
            }
            return State::Normal;
        }

        let slick = world.unclimbable_in(self.hitbox().offset(facing, 0), false);
        self.wall_boosting = self.climb_no_move_timer <= 0.0
            && !slick
            && world.wall_booster_in(self.hitbox(), self.facing);
        if self.wall_boosting {
            let step = WALL_BOOSTER_ACCEL * self.step;
            self.speed.y = approach(self.speed.y, WALL_BOOSTER_SPEED, step);
            // A jump or a fall over the top keeps part of the speed.
            self.set_lift_speed(vec2(0.0, 1.0) * self.speed.y.max(WALL_BOOSTER_LIFT));
        } else if self.climb_by_hand(world, input, slick) {
            return State::Normal;
        }

        // Only a held down lets the player slide off the bottom of a wall.
        if input.move_y() != 1 && self.speed.y > 0.0 && !self.hits(world, facing, 1) {
            self.speed.y = 0.0;
        }
        if self.climb_no_move_timer <= 0.0 {
            let cost = match self.last_climb_move {
                -1 => CLIMB_UP_COST,
                0 => CLIMB_STILL_COST,
                _ => 0.0,
            };
            // Rounded once, as in `per_tick`.
            let spent = f64::from(cost) * f64::from(self.step);
            self.stamina = (f64::from(self.stamina) - spent) as f32;
        }
        if self.stamina <= 0.0 {
            self.speed += self.lift_boost();
            return State::Normal;
        }
        State::Climb
    }

    /// Climbs a wall that does not move the player by itself. Returns true if
    /// that ends in a hop over the top.
    fn climb_by_hand<W: World>(&mut self, world: &mut W, input: &PlayerInput, slick: bool) -> bool {
        let mut target = 0.0;
        let mut may_slip = false;
        if self.climb_no_move_timer > 0.0 || slick {
            may_slip = true;
        } else if input.move_y() == -1 {
            target = CLIMB_UP_SPEED;
            let ledge = self.hitbox().offset(self.facing.sign() * 8, 0);
            let hop_blocked =
                world.ledge_blocked_for(ledge, self.collider.at(self.place()), self.facing)
                    || self.hits(world, 0, -6);
            if self.hits(world, 0, -1) || (hop_blocked && self.slips(world, -1)) {
                self.speed.y = self.speed.y.max(0.0);
                target = 0.0;
                may_slip = true;
            } else if self.slips(world, 0) {
                self.climb_hop(world);
                return true;
            }
        } else if input.move_y() == 1 {
            target = CLIMB_DOWN_SPEED;
            if self.on_ground {
                self.speed.y = self.speed.y.min(0.0);
                target = 0.0;
            } else {
                self.motion_particle = Some(MotionParticle::Slide);
            }
        } else {
            may_slip = true;
        }
        self.last_climb_move = sign(target);
        if may_slip && self.slips(world, 0) {
            target = CLIMB_SLIP_SPEED;
        }
        self.speed.y = approach(self.speed.y, target, CLIMB_ACCEL * self.step);
        false
    }

    /// Hops over the top of a wall. If the wall is still in the way, the
    /// sideways speed waits until the player has cleared it.
    fn climb_hop<W: World>(&mut self, world: &W) {
        let facing = self.facing.sign();
        let speed = facing as f32 * CLIMB_HOP_X;
        self.play_footstep_on_land = 0.5;
        self.hop_solid = world
            .solid_in(self.hitbox().offset(facing, 0))
            .and_then(|id| Some((id, world.solid(id)?.position)));
        if self.hop_solid.is_some() {
            self.hop_wait_x = facing;
            self.hop_wait_speed = speed;
        } else {
            self.hop_wait_x = 0;
            self.speed.x = speed;
        }
        self.low_friction_stop = LOW_FRICTION_STOP_TIME;
        self.speed.y = self.speed.y.min(CLIMB_HOP_Y);
        self.force_move_x = 0;
        self.force_move_timer = CLIMB_HOP_FORCE_TIME;
        self.no_wind_timer = CLIMB_HOP_NO_WIND_TIME;
        self.events.push(Event::ClimbedLedge);
    }

    fn can_dash<W: World>(&self, world: &W, input: &PlayerInput) -> bool {
        (input.dash.pressed() || input.crouch_dash.pressed())
            && self.dash_cooldown <= 0.0
            && self.dashes > 0
            && !input.talking
            && !self.booster_locked(world)
    }

    fn booster_locked<W: World>(&self, world: &W) -> bool {
        self.last_booster.is_some_and(|id| world.booster_locked(id))
    }

    fn start_dash(&mut self, input: &mut PlayerInput) -> State {
        self.dash_second = self.dashes == 2;
        self.dashes = (self.dashes - 1).max(0);
        self.consume_dash_press(input)
    }

    /// A dash out of water costs nothing.
    fn consume_dash_press(&mut self, input: &mut PlayerInput) -> State {
        self.dash_crouch = input.crouch_dash.pressed();
        input.dash.buffer = 0.0;
        input.crouch_dash.buffer = 0.0;
        State::Dash
    }

    /// Dashes in `direction`, a unit vector, at a scene's bidding. It needs no
    /// dash left but takes one if there is. As in the original, this does
    /// nothing more if the player is dashing already, except to turn a dash
    /// that has yet to launch.
    ///
    /// Call it where the scene runs, after the player's update, and take the
    /// events at once: the freeze starts on this tick. The dash launches in
    /// the second update after that.
    pub fn start_scripted_dash<W: World>(
        &mut self,
        world: &mut W,
        input: &mut PlayerInput,
        direction: Vec2,
    ) {
        // The start of a dash reads this, and the last update may be long ago.
        self.move_y = input.move_y();
        let next = self.start_dash(input);
        self.set_state(world, next);
        if let Some(Routine::DashStarted(scripted) | Routine::DashAiming(scripted)) =
            &mut self.routine
        {
            *scripted = Some(direction);
        }
    }

    fn begin_dash<W: World>(&mut self, world: &W) {
        self.routine = Some(if self.state == State::BirdDashTutorial {
            Routine::BirdDash(BirdDash::Started)
        } else {
            Routine::DashStarted(None)
        });
        self.dash_announced = false;
        self.dash_started_on_ground = self.on_ground;
        // Slow motion this deep is pause enough.
        if self.step > DELTA * 0.25 {
            self.events.push(Event::Freeze(DASH_FREEZE));
        }
        self.dash_cooldown = DASH_COOLDOWN;
        self.dash_refill_cooldown = DASH_REFILL_COOLDOWN;
        self.wall_slide_timer = WALL_SLIDE_TIME;
        self.dash_attack = DASH_ATTACK_TIME;
        if self.assists.super_dashing {
            self.dash_attack += SUPER_DASH_EXTRA_ATTACK;
        }
        self.dash_can_turn = true;
        self.glider_boost = GLIDER_BOOST_TIME;
        self.before_dash_speed = self.speed;
        self.speed = Vec2::ZERO;
        self.dash_direction = Vec2::ZERO;
        if !self.on_ground && self.is_ducking() && self.can_unduck(world) {
            self.set_ducking(false);
        } else if !self.is_ducking() && (self.dash_crouch || self.move_y == 1) {
            self.set_ducking(true);
        }
        self.start_dash_choice();
    }

    /// The aim of a dash, with the assists that change it.
    fn dash_aim(&self, input: &PlayerInput) -> Vec2 {
        match input.aim().normalized() {
            // The last aim holds until another replaces it.
            None if self.assists.dash_assist => self.last_aim,
            Some(aim) if self.assists.three_sixty_dashing => aim,
            _ => input.dash_aim(self.facing),
        }
    }

    fn start_dash_choice(&mut self) {
        if self.assists.dash_assist && !self.dash_crouch {
            if !self.has_aim {
                self.last_aim = vec2(1.0, 0.0) * self.facing.sign() as f32;
            }
            self.dash_choice = Some(false);
        }
    }

    /// With the dash assist on, a dash waits until the player presses dash, if
    /// need be, and lets go of it. While this returns true, the level should
    /// update nothing but the input, not even a running freeze. Call it once a
    /// tick, after [`PlayerInput::update`].
    pub fn choosing_dash(&mut self, input: &PlayerInput) -> bool {
        let Some(pressed) = self.dash_choice else {
            return false;
        };
        let waits = input.dash.held || !pressed;
        self.dash_choice = waits.then_some(pressed || input.dash.held);
        if waits {
            self.last_aim = self.dash_aim(input);
        }
        waits
    }

    /// The direction to show the player who is choosing one.
    pub fn dash_choice(&self) -> Option<Vec2> {
        self.dash_choice.map(|_| self.last_aim)
    }

    /// Tells the game that a dash has started, or its booster if it has one.
    fn announce_dash<W: World>(&mut self, world: &mut W) {
        if self.dash_announced {
            return;
        }
        self.dash_announced = true;
        if let Some(booster) = self.booster.take() {
            world.booster_dashed(booster, self.dash_direction);
        } else {
            if self.in_water(world) {
                self.audio_cues
                    .push(Cue::Player("event:/char/madeline/water_dash_gen"));
            }
            world.dash_started(self.dash_direction);
            self.events.push(Event::Dashed {
                direction: self.dash_direction,
                second: self.dash_second,
            });
        }
    }

    fn update_dash<W: World>(&mut self, world: &mut W, input: &mut PlayerInput) -> State {
        if self.assists.super_dashing {
            self.turn_dash(input);
            if self.can_dash(world, input) {
                self.start_dash(input);
                self.enter_state(world, State::Dash);
                return State::Dash;
            }
        }
        if self.held.is_none()
            && self.dash_direction != Vec2::ZERO
            && input.grab
            && !self.is_tired()
            && self.can_unduck(world)
            && self.pick_up(world)
        {
            return State::Pickup;
        }
        if self.jump_out_of_dash(world, input) {
            State::Normal
        } else {
            if self.speed != Vec2::ZERO {
                self.motion_particle = Some(MotionParticle::Dash);
            }
            State::Dash
        }
    }

    /// Bends a super dash towards the aim, unless that lies behind it.
    fn turn_dash(&mut self, input: &PlayerInput) {
        let Some(heading) = self.speed.normalized() else {
            return;
        };
        if !self.dash_can_turn || input.aim() == Vec2::ZERO {
            return;
        }
        let aim = snap_to_axes(self.dash_aim(input));
        let ahead = aim.dot(heading);
        if (-0.1..0.99).contains(&ahead) {
            let step = SUPER_DASH_TURN_SPEED * self.step;
            self.speed = self.speed.rotated_towards(aim.angle(), step);
            self.dash_direction = snap_to_axes(self.speed.normalized().unwrap_or(Vec2::ZERO));
        }
    }

    /// Lines a dash up with jump-through platforms, then tries every jump that
    /// can end it.
    fn jump_out_of_dash<W: World>(&mut self, world: &mut W, input: &mut PlayerInput) -> bool {
        let red = self.state == State::RedDash;
        let locked = red && self.booster_locked(world);
        if self.dash_direction.y.abs() < 0.1 {
            // A level dash that clips a jump-through platform steps onto it.
            // Each step can bring one higher platform into reach, so look
            // two steps up.
            let hitbox = self.hitbox();
            let reach = Rect::new(
                hitbox.x,
                hitbox.y - DASH_JUMP_THROUGH_NUDGE * 2,
                hitbox.width,
                hitbox.height + DASH_JUMP_THROUGH_NUDGE * 2,
            );
            for platform in world.jump_throughs_in(reach) {
                let hitbox = self.hitbox();
                let rise = platform.y - hitbox.bottom();
                if hitbox.overlaps(platform)
                    && -rise <= DASH_JUMP_THROUGH_NUDGE
                    && (red || !self.dash_correct_blocked(world, 0, rise))
                {
                    self.step_v(world, rise, OnHit::Ignore);
                }
            }
            if !locked && self.can_unduck(world) && input.jump.pressed() && self.jump_grace > 0.0 {
                self.super_jump(input);
                return true;
            }
        }
        !locked
            && input.jump.pressed()
            && self.can_unduck(world)
            && self.jump_off_walls(world, input)
    }

    fn finish_dash<W: World>(&mut self, world: &mut W, swap_cancel: Vec2) {
        self.end_dash_motion(swap_cancel);
        self.set_state(world, State::Normal);
    }

    fn end_dash_motion(&mut self, swap_cancel: Vec2) {
        self.auto_jump = true;
        self.auto_jump_timer = 0.0;
        if self.dash_direction.y <= 0.0 {
            self.speed = self.dash_direction * END_DASH_SPEED;
            self.speed.x *= swap_cancel.x;
            self.speed.y *= swap_cancel.y;
        }
        if self.speed.y < 0.0 {
            self.speed.y *= END_DASH_UP_MULT;
        }
    }

    fn launch_dash<W: World>(&mut self, world: &mut W, aim: Vec2, grab: bool) -> Option<Routine> {
        let direction = snap_to_axes(aim);
        self.speed = direction * DASH_SPEED;
        // A dash never slows a player who is already going faster its way.
        if sign(self.before_dash_speed.x) == sign(self.speed.x)
            && self.before_dash_speed.x.abs() > self.speed.x.abs()
        {
            self.speed.x = self.before_dash_speed.x;
        }
        if world.water_in(self.hitbox()).is_some() {
            self.speed = self.speed * SWIM_DASH_SPEED_MULT;
        }
        self.dash_direction = direction;
        self.glider_boost_direction = direction;
        if let Some(facing) = Facing::from_sign(sign(direction.x)) {
            self.facing = facing;
        }
        self.announce_dash(world);
        // A dash down into a dream block goes in rather than along the top.
        if self.on_ground && world.dream_block_in(self.hitbox().offset(0, 1)).is_none() {
            self.slide_diagonal_dash();
        }

        let (x, y) = (sign(self.dash_direction.x), sign(self.dash_direction.y));
        if x != 0 && grab {
            let side = world.swap_blocks_in(self.hitbox().offset(x, 0)).next();
            if side.is_some_and(|((dx, _), _)| dx == x) {
                self.set_state(world, State::Climb);
                self.speed = Vec2::ZERO;
                return None;
            }
        }

        // A rider gets each matching axis from the block. The same axes
        // stay cancelled when the dash ends, even if the player has left it.
        let mut swap_cancel = vec2(1.0, 1.0);
        for ((dx, dy), swapping) in world.swap_blocks_in(self.hitbox().offset(0, 1)) {
            if !swapping {
                continue;
            }
            if x != 0 && dx == x {
                self.speed.x = 0.0;
                swap_cancel.x = 0.0;
            }
            if y != 0 && dy == y {
                self.speed.y = 0.0;
                swap_cancel.y = 0.0;
            }
        }
        let wait = if self.assists.super_dashing {
            SUPER_DASH_TIME
        } else {
            DASH_TIME
        };
        Some(Routine::Dashing { wait, swap_cancel })
    }

    /// Turns a downward diagonal dash into a faster slide along the floor.
    fn slide_diagonal_dash(&mut self) {
        let direction = self.dash_direction;
        if direction.x != 0.0 && direction.y > 0.0 && self.speed.y > 0.0 {
            self.dash_direction = vec2(sign(direction.x) as f32, 0.0);
            self.speed.y = 0.0;
            self.speed.x *= DODGE_SLIDE_SPEED_MULT;
            self.set_ducking(true);
        }
    }

    fn update_swim<W: World>(&mut self, world: &mut W, input: &mut PlayerInput) -> State {
        if !self.in_water(world) {
            return State::Normal;
        }
        if self.can_unduck(world) {
            self.set_ducking(false);
        }
        if self.can_dash(world, input) {
            return self.consume_dash_press(input);
        }
        let facing = self.facing.sign();
        let underwater = self.water_at(world, -9);
        if !underwater
            && self.speed.y >= 0.0
            && input.grab
            && !self.is_tired()
            && self.can_unduck(world)
            && sign(self.speed.x) != -facing
            && self.climb_check(world, facing, 0)
        {
            if self.assists.no_grabbing {
                self.climb_trigger_dir = facing;
            } else if !self.step_v(world, -1, OnHit::Ignore) {
                self.set_ducking(false);
                return State::Climb;
            }
        }

        let aim = input.aim().normalized().unwrap_or(Vec2::ZERO);
        let swim = |speed: f32, max: f32, aim: f32| {
            let too_fast = speed.abs() > SWIM_MAX && sign(speed) == sign(aim);
            let rate = if too_fast { SWIM_REDUCE } else { SWIM_ACCEL };
            approach(speed, max * aim, rate * self.step)
        };
        let max_x = if underwater {
            SWIM_UNDERWATER_MAX
        } else {
            SWIM_MAX
        };
        self.speed.x = swim(self.speed.x, max_x, aim.x);
        if aim.y == 0.0 && !self.water_at(world, -18) {
            self.speed.y = approach(self.speed.y, SWIM_MAX_RISE, SWIM_ACCEL * self.step);
        } else if aim.y >= 0.0 || self.water_at(world, -9) {
            self.speed.y = swim(self.speed.y, SWIM_MAX, aim.y);
        }

        if !underwater
            && self.move_x != 0
            && self.hits(world, self.move_x, 0)
            && !self.hits(world, self.move_x, -3)
        {
            self.climb_hop(world);
        }
        if input.jump.pressed() && !self.water_at(world, -14) {
            self.jump(input);
            return State::Normal;
        }
        State::Swim
    }

    fn update_launch<W: World>(&mut self, world: &mut W, input: &mut PlayerInput) -> State {
        if let Some(target) = self.launch_target_x {
            self.move_towards_x(world, target, 60.0 * self.step);
        }
        if self.can_dash(world, input) {
            return self.start_dash(input);
        }
        if input.grab && !self.is_tired() && !self.is_ducking() && self.pick_up(world) {
            return State::Pickup;
        }
        let gravity = if self.speed.y < 0.0 { 450.0 } else { 225.0 };
        self.speed.y = approach(self.speed.y, MAX_FALL, gravity * self.step);
        self.speed.x = approach(self.speed.x, 0.0, 200.0 * self.step);
        if self.speed.length() < LAUNCH_CANCEL_THRESHOLD {
            State::Normal
        } else {
            State::Launch
        }
    }

    fn boost_dash(&self) -> State {
        if self.boost_red {
            State::RedDash
        } else {
            State::Dash
        }
    }

    fn update_boost<W: World>(&mut self, world: &mut W, input: &mut PlayerInput) -> State {
        let middle = self.center_from_feet();
        let target = self.boost_target + middle * -1.0 + input.aim() * BOOST_AIM_REACH;
        let to = approach_point(self.exact_position(), target, BOOST_MOVE_SPEED * self.step);
        self.move_to(world, to);
        if input.dash.pressed() || input.crouch_dash.pressed() {
            return self.consume_boost_press(input);
        }
        State::Boost
    }

    /// Unlike the other dashes, this one hides the press for the whole tick.
    fn consume_boost_press(&mut self, input: &mut PlayerInput) -> State {
        self.consume_dash_press(input);
        input.dash.pressed = false;
        self.boost_dash()
    }

    fn end_boost<W: World>(&mut self, world: &mut W) {
        let to = self.boost_target + self.center_from_feet() * -1.0;
        self.move_to(world, vec2(to.x.floor(), to.y.floor()));
    }

    fn center_from_feet(&self) -> Vec2 {
        let area = self.collider.area((0, 0));
        vec2(0.0, area.y as f32 + area.height as f32 / 2.0)
    }

    fn begin_red_dash<W: World>(&mut self, world: &W) {
        self.routine = Some(Routine::RedDashStarted);
        self.motion_particle = Some(MotionParticle::RedDash);
        self.dash_announced = false;
        self.dash_started_on_ground = false;
        self.events.push(Event::Freeze(DASH_FREEZE));
        self.dash_cooldown = DASH_COOLDOWN;
        self.dash_refill_cooldown = DASH_REFILL_COOLDOWN;
        self.dash_attack = DASH_ATTACK_TIME;
        self.glider_boost = GLIDER_BOOST_TIME;
        self.speed = Vec2::ZERO;
        self.dash_direction = Vec2::ZERO;
        if !self.on_ground && self.can_unduck(world) {
            self.set_ducking(false);
        }
        self.start_dash_choice();
    }

    fn update_red_dash<W: World>(&mut self, world: &mut W, input: &mut PlayerInput) -> State {
        self.glider_boost = 0.05;
        if self.can_dash(world, input) {
            self.start_dash(input)
        } else if self.jump_out_of_dash(world, input) {
            State::Normal
        } else {
            State::RedDash
        }
    }

    fn launch_red_dash<W: World>(&mut self, world: &mut W) {
        self.dash_direction = self.last_aim;
        self.glider_boost_direction = self.last_aim;
        self.speed = snap_to_axes(self.last_aim) * DASH_SPEED;
        if let Some(facing) = Facing::from_sign(sign(self.dash_direction.x)) {
            self.facing = facing;
        }
        self.announce_dash(world);
    }

    fn update_squash<W: World>(&mut self, world: &mut W, input: &mut PlayerInput) -> State {
        self.speed.x = approach(self.speed.x, 0.0, SQUASH_FRICTION * self.step);
        self.speed.y = approach(self.speed.y, 0.0, SQUASH_FRICTION * self.step);
        if input.jump.pressed() {
            if self.on_ground {
                self.jump(input);
            } else if !self.jump_off_walls(world, input) {
                input.jump.buffer = 0.0;
            }
            return State::Normal;
        }
        if self.can_dash(world, input) {
            return self.start_dash(input);
        }
        if input.grab && self.climb_check(world, self.facing.sign(), 0) {
            return State::Climb;
        }
        if self.squash_timer > 0.0 {
            self.squash_timer -= self.step;
            return State::Squash;
        }
        State::Normal
    }

    /// Whether a dash that hit something in `direction` enters a dream block
    /// there. It may shift the player a few pixels to clear a solid beside it.
    fn enters_dream_block<W: World>(&mut self, world: &W, direction: (i32, i32)) -> bool {
        let aim = (sign(self.dash_direction.x), sign(self.dash_direction.y));
        if !self.is_dash_attacking() || (direction.0 != aim.0 && direction.1 != aim.1) {
            return false;
        }
        let ahead = self.hitbox().offset(direction.0, direction.1);
        let Some(block) = world.dream_block_in(ahead) else {
            return false;
        };
        if world.solid_besides_dream_in(ahead) {
            let sideways = direction.0 != 0;
            let drift = if sideways { self.speed.y } else { self.speed.x };
            let shift = |by: i32| if sideways { (0, by) } else { (by, 0) };
            let clear = [(-1, drift <= 0.0), (1, drift >= 0.0)]
                .into_iter()
                .filter_map(|(side, allowed)| allowed.then_some(side))
                .flat_map(|side| (1..=DASH_CORNER_CORRECTION).map(move |i| shift(i * side)))
                .find(|&(x, y)| !world.solid_besides_dream_in(ahead.offset(x, y)));
            let Some((x, y)) = clear else {
                return false;
            };
            self.position.0 += x;
            self.position.1 += y;
        }
        self.dream_block = Some(block);
        true
    }

    fn update_dream_dash<W: World>(&mut self, world: &mut W, input: &mut PlayerInput) -> State {
        let from = self.position;
        self.move_naively(self.speed * self.step);
        count_down(&mut self.dream_min_timer, self.step);
        if let Some(block) = world.dream_block_in(self.hitbox()) {
            self.dream_block = Some(block);
            return State::DreamDash;
        }
        if self.stuck_after_dream(world) {
            if self.die(Vec2::ZERO) {
                self.drop_held(world);
                return State::Dead;
            }
            // The invincible turn back instead.
            self.audio_cues
                .push(Cue::Player("event:/game/general/assist_dreamblockbounce"));
            self.position = from;
            self.speed = self.speed * -1.0;
            return State::DreamDash;
        }
        if self.dream_min_timer > 0.0 {
            return State::DreamDash;
        }
        self.events.push(Event::Freeze(DASH_FREEZE));
        let side = sign(self.dash_direction.x);
        if input.jump.pressed() && side != 0 {
            self.dream_jump = true;
            self.jump(input);
        } else if side != 0 || self.dash_direction.y >= 0.0 {
            // Step back to the block just left, so that a grab can reach it.
            if side != 0 && self.hits(world, -side * DREAM_DASH_END_WIGGLE, 0) {
                self.step_h(world, -side * DREAM_DASH_END_WIGGLE, OnHit::Ignore);
            }
            if input.grab
                && let Some(facing) = Facing::from_sign(self.move_x)
                && self.climb_check(world, self.move_x, 0)
            {
                self.facing = facing;
                if !self.assists.no_grabbing {
                    return State::Climb;
                }
                self.climb_trigger_dir = self.move_x;
                self.speed.x = 0.0;
            }
        }
        State::Normal
    }

    /// Looks for room around a player who came out of a dream block inside a
    /// solid. Returns true if there is none.
    fn stuck_after_dream<W: World>(&mut self, world: &W) -> bool {
        if !self.hits(world, 0, 0) {
            return false;
        }
        for x in (1..=DREAM_DASH_END_WIGGLE).flat_map(|x| [-x, x]) {
            for y in (1..=DREAM_DASH_END_WIGGLE).flat_map(|y| [-y, y]) {
                if !self.hits(world, x, y) {
                    self.position.0 += x;
                    self.position.1 += y;
                    return false;
                }
            }
        }
        true
    }

    fn end_dream_dash<W: World>(&mut self, world: &mut W) {
        if !self.dream_jump {
            self.auto_jump = true;
            self.auto_jump_timer = 0.0;
        }
        self.refill_for_bounce();
        if let Some(block) = self.dream_block.take() {
            if self.dash_direction.x == 0.0 {
                self.jump_grace = 0.0;
            } else {
                self.jump_grace = JUMP_GRACE_TIME;
                self.dream_jump = true;
            }
            world.left_dream_block(block);
        }
    }

    fn begin_fly(&mut self) {
        self.routine = Some(Routine::FlyIntro);
        self.fly_intro.get_or_insert((0, 0.0));
        self.fly_transforming = true;
        self.fly_timer = FLY_TIME;
        self.fly_speed_lerp = 0.0;
        self.jump_grace = 0.0;
        self.set_shape(Shape::Flying);
    }

    /// The opening lasts as long as the sprite's animation, which plays at half
    /// rate in low gravity.
    fn advance_fly_intro<W: World>(&mut self, world: &W) {
        if let Some((frame, time)) = &mut self.fly_intro {
            *time += if world.space() {
                self.step * 0.5
            } else {
                self.step
            };
            if *time >= FLY_INTRO_FRAME_TIME {
                *time -= FLY_INTRO_FRAME_TIME;
                *frame += 1;
                if *frame == FLY_INTRO_FRAMES {
                    self.fly_intro = None;
                }
            }
        }
    }

    fn launch_fly(&mut self, input: &PlayerInput) {
        self.fly_transforming = false;
        self.fly_timer = FLY_TIME;
        self.refill_dash();
        self.stamina = MAX_STAMINA;
        let aim = input.aim();
        self.fly_direction = if aim == Vec2::ZERO {
            vec2(1.0, 0.0) * self.facing.sign() as f32
        } else {
            aim
        };
        self.speed = self.fly_direction * FLY_START_SPEED;
    }

    fn update_fly<W: World>(&mut self, world: &mut W, input: &mut PlayerInput) -> State {
        if self.fly_transforming {
            let step = FLY_TRANSFORM_FRICTION * self.step;
            self.speed = approach_point(self.speed, Vec2::ZERO, step);
            return State::Fly;
        }
        self.steer_flight(input.aim());

        if input.jump.pressed() {
            if self.ground_below(world, 3) {
                self.jump(input);
                return State::Normal;
            }
            for side in [-1, 1] {
                if self.wall_jump_check(world, side) {
                    self.wall_jump(world, input, -side);
                    return State::Normal;
                }
            }
        }
        if input.grab {
            for facing in [Facing::Right, Facing::Left] {
                let side = facing.sign();
                if input.move_x() != -side && self.climb_check(world, side, 0) {
                    self.facing = facing;
                    if !self.assists.no_grabbing {
                        return State::Climb;
                    }
                    self.speed = Vec2::ZERO;
                    self.climb_trigger_dir = side;
                    return State::Normal;
                }
            }
        }
        if self.can_dash(world, input) {
            return self.start_dash(input);
        }
        self.fly_timer -= self.step;
        if self.fly_timer > 0.0 {
            return State::Fly;
        }

        if input.move_y() == -1 {
            self.speed.y = FLY_EXIT_UP;
        }
        if input.move_y() < 1 {
            self.var_jump_speed = self.speed.y;
            self.auto_jump = true;
            self.auto_jump_timer = 0.0;
            self.var_jump_timer = VAR_JUMP_TIME;
        }
        self.speed.y = self.speed.y.min(0.0);
        self.speed.x = self.speed.x.clamp(-FLY_MAX_EXIT_X, FLY_MAX_EXIT_X);
        State::Normal
    }

    /// Turns the flight towards `aim`. With no aim it glides on slowly.
    fn steer_flight(&mut self, aim: Vec2) {
        let slow = aim == Vec2::ZERO;
        let aim = if slow { self.fly_direction } else { aim };
        let direction = match self.speed.normalized() {
            Some(heading) => heading.rotated_towards(aim.angle(), FLY_ROTATE_SPEED * self.step),
            None => aim,
        };
        self.fly_direction = direction;
        // Holding a steady course builds up speed.
        let max = if !slow && direction != Vec2::ZERO && direction.dot(aim) >= 0.45 {
            self.fly_speed_lerp = approach(self.fly_speed_lerp, 1.0, self.step);
            let gain = f64::from(FLY_MAX_SPEED - FLY_TARGET_SPEED);
            (f64::from(FLY_TARGET_SPEED) + gain * f64::from(self.fly_speed_lerp)) as f32
        } else {
            self.fly_speed_lerp = 0.0;
            if slow {
                FLY_SLOW_SPEED
            } else {
                FLY_TARGET_SPEED
            }
        };
        let speed = approach(self.speed.length(), max, FLY_ACCEL * self.step);
        self.speed = direction * speed;
    }

    /// Stands the player up, or ducks them. The flying hitbox ends two pixels
    /// above the feet, so in a tight spot the player moves up by that much and
    /// then lies inside it. That fails only if the flying hitbox was itself in
    /// a solid, as after ducking into flight under a low ceiling. The original
    /// crashes there; here the player ducks where they are.
    fn end_fly<W: World>(&mut self, world: &W) {
        self.set_ducking(false);
        if self.hits(world, 0, 0) {
            self.position.1 -= 2;
            if self.hits(world, 0, 0) {
                self.set_ducking(true);
                if self.hits(world, 0, 0) {
                    self.position.1 += 2;
                }
            }
        }
    }

    // Carrying

    /// Picks up something in reach, if there is anything.
    fn pick_up<W: World>(&mut self, world: &mut W) -> bool {
        let Some(found) = world.pick_up(self.hitbox()) else {
            return false;
        };
        self.set_ducking(false);
        self.held = Some((found.id, found.heavy));
        self.min_hold_timer = MIN_HOLD_TIME;
        self.carry_offset = found.position - self.place();
        true
    }

    fn finish_pickup<W: World>(
        &mut self,
        world: &mut W,
        input: &PlayerInput,
        speed: Vec2,
        var_jump: f32,
    ) {
        // Rust leaves open which zero `min` returns; the original's is positive.
        let fall = if speed.y < 0.0 { speed.y } else { 0.0 };
        self.speed = vec2(speed.x, fall);
        self.var_jump_timer = var_jump;
        self.set_state(world, State::Normal);
        if !self.holds_glider() {
            return;
        }
        // A glider caught out of an upward dash or jump shoots up.
        let up = self.glider_boost_direction.y;
        if self.glider_boost > 0.0 && up < 0.0 {
            self.glider_boost = 0.0;
            self.speed.y = self.speed.y.min(GLIDER_BOOST_SPEED * up.abs());
        } else if self.speed.y < 0.0 {
            self.speed.y = self.speed.y.min(JUMP_SPEED);
        }
        if self.on_ground && input.move_y() == 1 {
            self.glide_down = true;
        }
    }

    /// The ducking and letting go of a player with full hands.
    fn update_hold<W: World>(&mut self, world: &mut W, input: &PlayerInput) {
        let down = input.move_y() == 1;
        if !input.grab && self.min_hold_timer <= 0.0 {
            if down {
                self.drop_held(world);
            } else {
                let side = self.facing.sign() as f32;
                self.release_held(world, vec2(1.0, 0.0) * side);
                self.speed.x += THROW_RECOIL * -side;
            }
        }
        if !self.on_ground {
            return;
        }
        if !self.is_ducking() && down && self.speed.y >= 0.0 && !self.glide_down {
            self.drop_held(world);
            self.set_ducking(true);
        } else if self.is_ducking() && self.speed.y >= 0.0 {
            if self.can_unduck(world) {
                self.set_ducking(false);
            } else {
                self.drop_held(world);
            }
        } else if !down {
            self.glide_down = false;
        }
    }

    fn update_carry<W: World>(&self, world: &mut W) {
        if let Some((id, _)) = self.held {
            let hands = vec2(0.0, 1.0) * world.hands_offset();
            world.carry(id, self.place() + self.carry_offset + hands);
        }
    }

    pub(crate) fn release_held<W: World>(&mut self, world: &mut W, force: Vec2) {
        if let Some((id, _)) = self.held.take() {
            world.release(id, force);
            if force.x != 0.0 && force.y == 0.0 {
                self.events.push(Event::ThrewHeld);
            }
        }
    }

    /// Puts down whatever the player holds.
    pub fn drop_held<W: World>(&mut self, world: &mut W) {
        self.release_held(world, Vec2::ZERO);
    }

    /// Empties the player's hands when the object in them has slipped away by
    /// itself, or gone from the room. [`World::release`] is not called.
    pub fn let_go(&mut self) {
        self.held = None;
    }

    // The summit launch

    /// Sends the player up through the rest of the room, drifting towards
    /// `target_x`. Leaving through the top with
    /// [`Player::before_up_transition`] lands them in the next room.
    pub fn summit_launch<W: World>(&mut self, world: &mut W, target_x: f32) {
        self.summit_target_x = target_x;
        self.set_state(world, State::SummitLaunch);
    }

    /// Ends a summit launch in mid air.
    pub fn stop_summit_launch<W: World>(&mut self, world: &mut W) {
        self.set_state(world, State::Normal);
        self.speed.y = BOUNCE_SPEED;
        self.var_jump_speed = BOUNCE_SPEED;
        self.auto_jump = true;
    }

    fn update_summit_launch<W: World>(&mut self, world: &mut W) -> State {
        self.motion_particle = Some(MotionParticle::SummitLaunch);
        self.facing = Facing::Right;
        self.move_towards_x(world, self.summit_target_x, 20.0 * self.step);
        self.speed = SUMMIT_LAUNCH_SPEED;
        let (x, y) = self.position;
        if world.break_spinner(Rect::new(x - 4, y - 40, 8, 12)) {
            self.events.push(Event::Freeze(SUMMIT_LAUNCH_FREEZE));
        }
        State::SummitLaunch
    }

    /// Climbs into the new room at 120 pixels a second, through anything, to a
    /// fixed height above its floor. The original's step is a few millionths of
    /// a pixel longer, which it rounds away at the end.
    fn rise_from_summit<W: World>(&mut self, world: &W) -> Routine {
        if self.position.1 > world.bounds().bottom() - 32 {
            self.position.1 -= 2;
            return Routine::SummitRising;
        }
        self.speed.y = -100.0;
        self.slow_summit_rise()
    }

    fn fall_onto_summit(&mut self) {
        // Rounded once, as in `per_tick`.
        let gain = f64::from(SUMMIT_LAND_GRAVITY) * f64::from(self.step);
        self.speed.y = (f64::from(self.speed.y) + gain) as f32;
    }

    fn slow_summit_rise(&mut self) -> Routine {
        if self.speed.y < 0.0 {
            self.fall_onto_summit();
            return Routine::SummitSlowing;
        }
        self.speed.y = 0.0;
        Routine::SummitHanging(0.2)
    }

    // Farewell's birds

    /// Lets the bird at `bird` take hold of the player, who drops what they
    /// hold. Returns false if one already has them, or if they are dead.
    /// Their speed is left for the caller, who needs it and then clears it.
    pub fn start_bird_fling<W: World>(&mut self, world: &mut W, bird: Vec2) -> bool {
        if matches!(self.state, State::BirdFling | State::Dead) {
            return false;
        }
        self.bird = bird;
        self.set_state(world, State::BirdFling);
        self.drop_held(world);
        true
    }

    /// Tells the player where the bird that holds them has moved to. Call it
    /// after each move of the bird: they go there in their next update.
    pub fn follow_bird(&mut self, bird: Vec2) {
        self.bird = bird;
    }

    /// Throws the player to the right at `speed`, as if they still held jump.
    pub fn finish_bird_fling<W: World>(&mut self, world: &mut W, speed: Vec2) {
        if self.state == State::Dead {
            return;
        }
        self.set_state(world, State::Normal);
        self.auto_jump = true;
        self.force_move_x = 1;
        self.force_move_timer = 0.2;
        self.speed = speed;
        self.var_jump_timer = 0.2;
        self.var_jump_speed = speed.y;
    }

    /// Hangs from the bird's claws, or catches up with them.
    fn update_bird_fling<W: World>(&mut self, world: &mut W) -> State {
        let step = 250.0 * self.step;
        self.move_towards_x(world, self.bird.x, step);
        let height = self.hitbox().height as f32;
        self.move_towards_y(world, self.bird.y + 8.0 + height, step);
        State::BirdFling
    }

    // Scenes

    /// Farewell's script already moved the actor this turn. Preserve the
    /// pre-movement ground sample for the first ordinary turn after release.
    pub(crate) fn apply_scene_step<W: World>(
        &mut self,
        world: &mut W,
        state: State,
        remainder: Vec2,
        on_ground: bool,
    ) {
        self.set_state(world, state);
        self.remainder = remainder;
        self.on_ground = on_ground;
        self.was_on_ground = on_ground;
    }

    pub(crate) fn finish_scene<W: World>(&mut self, world: &mut W) {
        self.set_state(world, State::Normal);
    }

    /// Takes the player's control away for a scene, which ends what they were
    /// doing. A jump still held goes on rising, as in the original. Go on
    /// calling [`Player::update`].
    pub fn start_dummy<W: World>(&mut self, world: &mut W) {
        self.set_state(world, State::Dummy);
    }

    pub(crate) fn start_bird_dash_tutorial<W: World>(&mut self, world: &mut W) {
        self.set_state(world, State::BirdDashTutorial);
    }

    // Each return yields one player update. The end of the dash and the
    // first step of the fall, for example, happen on the same turn.
    fn advance_bird_dash<W: World>(&mut self, world: &mut W, mut phase: BirdDash) -> Option<BirdDash> {
        use BirdDash::*;
        loop {
            phase = match phase {
                Started => return Some(Aiming),
                Aiming => {
                    let diagonal = std::f32::consts::FRAC_1_SQRT_2;
                    self.dash_direction = vec2(diagonal, -diagonal);
                    self.facing = Facing::Right;
                    self.speed = self.dash_direction * DASH_SPEED;
                    self.events.push(Event::BirdDash(self.dash_direction));
                    return Some(Dashing(0.0));
                }
                Dashing(elapsed) if elapsed + self.step < DASH_TIME => {
                    return Some(Dashing(elapsed + self.step));
                }
                Dashing(_) => {
                    self.end_dash_motion(vec2(1.0, 1.0));
                    Falling
                }
                Falling if self.touches_ground(world) => {
                    self.speed.y = 0.0;
                    Sliding
                }
                Falling => {
                    self.speed.y = approach(self.speed.y, MAX_FALL, GRAVITY * self.step);
                    if self.hitbox().y > world.bounds().bottom() && self.die(Vec2::ZERO) {
                        self.drop_held(world);
                        return None;
                    }
                    return Some(if self.hits(world, 1, 0) { Catch } else { Falling });
                }
                Sliding if self.speed.x == 0.0 => return None,
                Sliding => {
                    self.speed.x = approach(self.speed.x, 0.0, 240.0 * self.step);
                    return Some(Sliding);
                }
                Catch => {
                    self.speed.y = 0.0;
                    return Some(Holding(0.2));
                }
                Holding(wait) if wait > 0.0 => return Some(Holding(wait - self.step)),
                Holding(_) => Climbing,
                Climbing => {
                    let mut at = self.place();
                    if self.hits(world, 1, 0) {
                        at.y = (f64::from(at.y) + f64::from(CLIMB_UP_SPEED) * f64::from(self.step)) as f32;
                        self.set_place(at);
                        return Some(Climbing);
                    }
                    at.y = at.y.round_ties_even();
                    self.set_place(at);
                    self.events.push(Event::ClimbedLedge);
                    self.speed.y = JUMP_SPEED;
                    Jumping
                }
                Jumping if self.touches_ground(world) => {
                    self.speed = Vec2::ZERO;
                    Walking(0.0)
                }
                Jumping => {
                    self.speed.y = approach(self.speed.y, MAX_FALL, GRAVITY * self.step);
                    self.speed.x = 20.0;
                    return Some(Jumping);
                }
                Walking(elapsed) if elapsed < 0.5 => {
                    let mut at = self.place();
                    at.x = (f64::from(at.x) + 32.0 * f64::from(self.step)) as f32;
                    self.set_place(at);
                    return Some(Walking(elapsed + self.step));
                }
                Walking(_) => return None,
            };
        }
    }

    /// StFrozen keeps the current speed and animation until the scene changes them.
    pub(crate) fn start_frozen<W: World>(&mut self, world: &mut W) {
        self.set_state(world, State::Frozen);
    }

    /// The sleeper in the Temple void still takes a player turn in midair.
    pub(crate) fn start_temple_void_sleep<W: World>(&mut self, world: &mut W) {
        self.start_dummy(world);
        self.facing = Facing::Right;
        self.dummy_gravity = false;
    }

    /// Gives control back.
    pub fn stop_dummy<W: World>(&mut self, world: &mut W) {
        if self.state == State::Dummy {
            self.set_state(world, State::Normal);
        }
    }

    /// A negative speed walks backwards without changing the facing.
    pub(crate) fn walk_dummy(&mut self, facing: Facing, speed: f32) {
        self.dummy_moving = true;
        self.facing = facing;
        self.speed.x = approach(self.speed.x, facing.sign() as f32 * speed, RUN_ACCEL * self.step);
    }

    /// DummyWalkTo and DummyRunTo coast. DummyWalkToExact stops at once.
    pub(crate) fn coast_dummy(&mut self) {
        self.dummy_moving = false;
    }

    pub(crate) fn end_dummy_walk(&mut self, facing: Facing, snap: Option<i32>) {
        self.coast_dummy();
        self.facing = facing;
        self.speed.x = 0.0;
        if let Some(x) = snap {
            self.position.0 = x;
        }
    }

    fn update_dummy<W: World>(&mut self, world: &W, input: &PlayerInput) {
        if self.can_unduck(world) {
            self.set_ducking(false);
        }
        let jumps = self.auto_jump || input.jump.held;
        if !self.on_ground && self.dummy_gravity {
            let floats = self.speed.y.abs() < HALF_GRAVITY_THRESHOLD && jumps;
            let peak: f32 = if floats { 0.5 } else { 1.0 };
            // The original stores this product, so it is rounded by itself.
            let mult = peak * if world.space() { SPACE_MULT } else { 1.0 };
            let gravity = self.per_tick(GRAVITY, mult.into());
            self.speed.y = approach(self.speed.y, MAX_FALL, gravity);
        }
        if self.var_jump_timer > 0.0 {
            if jumps {
                self.speed.y = self.speed.y.min(self.var_jump_speed);
            } else {
                self.var_jump_timer = 0.0;
            }
        }
        if self.dummy_moving {
            return;
        }
        if self.dummy_maxspeed && self.speed.x.abs() > MAX_RUN {
            let most = MAX_RUN * sign(self.speed.x) as f32;
            self.speed.x = approach(self.speed.x, most, DUMMY_SLOW_DOWN * self.step);
        }
        if self.dummy_friction {
            self.speed.x = approach(self.speed.x, 0.0, RUN_ACCEL * self.step);
        }
    }

    /// `Player.DummyFriction` and `Player.DummyMaxspeed`, which the Summit's
    /// credits turn off so that scripted speeds hold.
    pub(crate) fn set_dummy_friction(&mut self, on: bool) {
        self.dummy_friction = on;
    }

    pub(crate) fn set_dummy_maxspeed(&mut self, on: bool) {
        self.dummy_maxspeed = on;
    }

    /// `Player.Jump()` at a scene's bidding: the jump a button would make,
    /// with the player's current forced direction.
    pub(crate) fn jump_now(&mut self) {
        let x = self.speed.x + JUMP_H_BOOST * self.move_x as f32;
        self.leave_surface();
        self.auto_jump = false;
        self.speed = vec2(x, JUMP_SPEED) + self.lift_boost();
        self.var_jump_timer = VAR_JUMP_TIME;
        self.var_jump_speed = self.speed.y;
        self.events.push(Event::Jumped(Jump::Normal));
        self.note_jump();
    }

    /// `AutoJump` and `AutoJumpTimer`, which hold a jump up for a while.
    pub(crate) fn set_auto_jump(&mut self, timer: f32) {
        self.auto_jump = true;
        self.auto_jump_timer = timer;
    }

    /// `Actor.OnGround(int downCheck)`: ground the given distance below the
    /// feet, rather than the cached answer of the last step.
    pub(crate) fn on_ground_within<W: World>(&self, world: &W, distance: i32) -> bool {
        ground_below(world, self.hitbox(), distance)
    }

    /// `Player.CollideCheck<Solid>(Position + offset)`: whether the player's
    /// collider would touch a solid at that offset.
    pub(crate) fn collides_solid_at<W: World>(&self, world: &W, offset: (i32, i32)) -> bool {
        world
            .solid_in(self.hitbox().offset(offset.0, offset.1))
            .is_some()
    }

    /// Starts the Temple's shaft fall at its middle. The normal speed step moves
    /// the player after this update, as `Player.Update` does for state 20.
    pub fn start_temple_fall<W: World>(&mut self, world: &mut W, middle: f32) {
        if self.state == State::Dead {
            return;
        }
        self.temple_shaft_middle = middle;
        self.set_state(world, State::TempleFall);
    }

    fn update_temple_fall(&mut self) -> State {
        self.facing = Facing::Right;
        if !self.on_ground {
            let offset = self.temple_shaft_middle - self.position().0 as f32;
            let side = if offset.abs() > 4.0 { sign(offset) } else { 0 };
            self.speed.x = approach(self.speed.x, 54.000_004 * side as f32, 325.0 * self.step);
            self.speed.y = approach(self.speed.y, 320.0, 225.0 * self.step);
        }
        State::TempleFall
    }

    fn advance_temple_fall<W: World>(
        &mut self,
        world: &mut W,
        phase: TempleFall,
    ) -> Option<Routine> {
        let routine = match phase {
            TempleFall::Started => TempleFall::Falls,
            TempleFall::Falls if !self.on_ground => TempleFall::Falls,
            TempleFall::Falls => {
                self.speed.x = 0.0;
                self.events.push(Event::TempleLanded { dashes: self.dashes });
                TempleFall::Lands(0.0)
            }
            TempleFall::Lands(seconds) => {
                // The first yield was on landing. Each resume advances the
                // loop counter before deciding whether to yield again.
                let elapsed = seconds + self.step;
                if elapsed >= 1.0 {
                    self.set_state(world, State::Normal);
                    return None;
                }
                TempleFall::Lands(elapsed)
            }
        };
        Some(Routine::TempleFalling(routine))
    }

    /// Collectibles moves the bubble itself. The flight outlasts the player's
    /// timers, so only facing, inventory, dashes and stamina carry through.
    pub(crate) fn begin_bubble_return(&mut self) {
        let mut bubble = Player::new(self.position(), self.inventory);
        bubble.state = State::CassetteFlight;
        bubble.facing = self.facing;
        bubble.dashes = self.dashes;
        bubble.stamina = self.stamina;
        bubble.set_remainder(self.remainder());
        *self = bubble;
    }

    pub(crate) fn end_bubble_return(&mut self) {
        self.state = State::Normal;
    }

    /// Sends the player to `target` in a cassette's bubble, along a curve bent
    /// towards `control`. They drop what they hold. [`Player::update`] flies
    /// them, and gives control back at the end.
    pub fn start_cassette_flight<W: World>(&mut self, world: &mut W, target: Vec2, control: Vec2) {
        if self.state == State::Dead {
            return;
        }
        self.set_state(world, State::CassetteFlight);
        self.cassette_flight = Some(CassetteFlight {
            has_begun: false,
            follows: false,
            from: self.place(),
            control,
            target,
            progress: 0.0,
        });
        self.speed = Vec2::ZERO;
        self.drop_held(world);
    }

    /// The flight that a cassette sent the player on, until it ends.
    pub fn cassette_flight(&self) -> Option<&CassetteFlight> {
        self.cassette_flight.as_ref()
    }

    fn follow_curve(&mut self) -> Routine {
        let step = CASSETTE_FLY_RATE * self.step;
        match &mut self.cassette_flight {
            Some(flight) if flight.progress < 1.0 => {
                let place = flight.advance(step);
                self.set_place(place);
                return Routine::CassetteFlying;
            }
            Some(flight) => {
                let end = flight.target;
                self.set_place(end);
            }
            None => {}
        }
        Routine::CassetteLanding(CASSETTE_LAND_TIME)
    }

    // Hiccups

    fn update_hiccups<W: World>(&mut self, world: &mut W) {
        if self.hiccup_timer <= 0.0 {
            self.hiccup_timer = world.next_hiccup();
        }
        let rate = if self.is_ducking() { 0.5 } else { 1.0 };
        self.hiccup_timer -= self.step * rate;
        if self.hiccup_timer <= 0.0 {
            self.hiccup(world);
        }
    }

    /// Jolts the player: a small hop, a push off a wall, or a turn in flight.
    fn hiccup<W: World>(&mut self, world: &mut W) {
        match self.state {
            State::Dummy
            | State::BirdDashTutorial
            | State::Frozen
            | State::CassetteFlight
            | State::Respawn
            | State::WalkIn
            | State::WakeUp
            | State::ThinkForABit
            | State::MoonJump
            | State::SummitLaunch
            | State::SummitLand
            | State::BirdFling
            | State::Dead => return,
            State::Boost | State::Launch => {}
            State::Fly => {
                let turn = if self.speed.x > 0.0 { 1.0 } else { -1.0 };
                self.speed = self.speed.rotated(turn * HICCUP_FLY_TURN);
            }
            State::RedDash | State::DreamDash => {
                let back = self.speed.x < 0.0 || (self.speed.x == 0.0 && self.speed.y < 0.0);
                let turn = if back { 1.0 } else { -1.0 };
                self.speed = self.speed.rotated(turn * HICCUP_TURN);
            }
            State::Climb => {
                self.set_state(world, State::Normal);
                self.hiccup_hop();
                self.speed.x = -WALL_JUMP_H_SPEED * self.facing.sign() as f32;
            }
            _ => {
                self.set_state(world, State::Normal);
                self.speed.x = approach(self.speed.x, 0.0, 40.0);
                if self.speed.y > HICCUP_SPEED {
                    self.hiccup_hop();
                    if self.jump_grace > 0.0 {
                        self.jump_grace = 0.6;
                    }
                }
            }
        }
        let event = if self.is_ducking() {
            "event:/new_content/char/madeline/hiccup_ducking"
        } else {
            "event:/new_content/char/madeline/hiccup_standing"
        };
        self.audio_cues.push(Cue::Player(event));
        world.hiccuped();
    }

    fn hiccup_hop(&mut self) {
        self.speed.y = HICCUP_SPEED;
        self.var_jump_speed = HICCUP_SPEED;
        self.var_jump_timer = HICCUP_VAR_JUMP_TIME;
        self.auto_jump = true;
        self.auto_jump_timer = 0.0;
    }

    // Jumps

    /// Clears what every jump, bounce and launch from a surface clears.
    fn leave_surface(&mut self) {
        self.jump_grace = 0.0;
        self.dash_attack = 0.0;
        self.glider_boost = 0.0;
        self.wall_slide_timer = WALL_SLIDE_TIME;
        self.wall_boost_timer = 0.0;
    }

    fn start_jump(&mut self, input: &mut PlayerInput, speed: Vec2, var_time: f32, jump: Jump) {
        input.jump.buffer = 0.0;
        self.leave_surface();
        self.auto_jump = false;
        self.speed = speed + self.lift_boost();
        self.var_jump_timer = var_time;
        self.var_jump_speed = self.speed.y;
        self.events.push(Event::Jumped(jump));
    }

    fn jump(&mut self, input: &mut PlayerInput) {
        let x = self.speed.x + JUMP_H_BOOST * self.move_x as f32;
        self.start_jump(input, vec2(x, JUMP_SPEED), VAR_JUMP_TIME, Jump::Normal);
        self.note_jump();
    }

    fn climb_jump(&mut self, input: &mut PlayerInput) {
        if !self.on_ground {
            self.stamina -= CLIMB_JUMP_COST;
        }
        self.dream_jump = false;
        let x = self.speed.x + JUMP_H_BOOST * self.move_x as f32;
        self.start_jump(input, vec2(x, JUMP_SPEED), VAR_JUMP_TIME, Jump::Climb);
        if self.move_x == 0 {
            self.wall_boost_dir = -self.facing.sign();
            self.wall_boost_timer = CLIMB_JUMP_BOOST_TIME;
        }
    }

    fn super_jump(&mut self, input: &mut PlayerInput) {
        let slide = self.is_ducking();
        if slide {
            self.set_ducking(false);
        }
        let jump = if slide { Jump::SuperSlide } else { Jump::Super };
        let speed = vec2(SUPER_JUMP_H * self.facing.sign() as f32, JUMP_SPEED);
        self.start_jump(input, speed, VAR_JUMP_TIME, jump);
        if slide {
            // This also scales the lift that `start_jump` added.
            self.speed.x *= DUCK_SUPER_JUMP_X_MULT;
            self.speed.y *= DUCK_SUPER_JUMP_Y_MULT;
            self.var_jump_speed = self.speed.y;
        }
        let angle = if slide { -3.0 / 16.0 } else { -0.25 };
        self.glider_boost = GLIDER_BOOST_TIME;
        self.glider_boost_direction = Vec2::from_angle(std::f32::consts::PI * angle);
    }

    fn wall_jump<W: World>(&mut self, world: &W, input: &mut PlayerInput, direction: i32) {
        self.set_ducking(false);
        self.low_friction_stop = LOW_FRICTION_STOP_TIME;
        if self.holds_glider() {
            self.force_move_x = direction;
            self.force_move_timer = GLIDER_WALL_JUMP_FORCE_TIME;
        } else if self.move_x != 0 {
            self.force_move_x = direction;
            self.force_move_timer = WALL_JUMP_FORCE_TIME;
        }
        if self.current_lift_speed() == Vec2::ZERO
            && let Some(id) = world.solid_in(self.hitbox().offset(-direction * WALL_JUMP_CHECK, 0))
            && let Some(wall) = world.solid(id)
        {
            self.set_lift_speed(wall.lift_speed);
        }
        let speed = vec2(WALL_JUMP_H_SPEED * direction as f32, JUMP_SPEED);
        self.start_jump(input, speed, VAR_JUMP_TIME, Jump::Wall(away(direction)));
    }

    fn super_wall_jump(&mut self, input: &mut PlayerInput, direction: i32) {
        self.set_ducking(false);
        let speed = vec2(SUPER_WALL_JUMP_H * direction as f32, SUPER_WALL_JUMP_SPEED);
        let jump = Jump::SuperWall(away(direction));
        self.start_jump(input, speed, SUPER_WALL_JUMP_VAR_TIME, jump);
        self.glider_boost = GLIDER_BOOST_TIME;
        self.glider_boost_direction = vec2(0.0, -1.0);
    }

    /// Jumps off a wall in reach, trying the right side first.
    fn jump_off_walls<W: World>(&mut self, world: &W, input: &mut PlayerInput) -> bool {
        let Some(side) = [1, -1]
            .into_iter()
            .find(|&side| self.wall_jump_check(world, side))
        else {
            return false;
        };
        let steep_dash = self.dash_direction.x.abs() <= 0.2 && self.dash_direction.y <= -0.75;
        // During a steep dash, a held grab does not get in the way of the
        // super wall jump. Just after one, it does.
        let climbs = self.facing.sign() == side
            && input.grab
            && self.stamina > 0.0
            && self.held.is_none()
            && !(self.assists.no_grabbing && self.state == State::Normal)
            && !(steep_dash && matches!(self.state, State::Dash | State::RedDash))
            && !world.unclimbable_in(self.hitbox().offset(side * WALL_JUMP_CHECK, 0), false);
        if climbs {
            self.climb_jump(input);
        } else if steep_dash && (self.state == State::Dash || self.is_dash_attacking()) {
            self.super_wall_jump(input, -side);
        } else {
            self.wall_jump(world, input, -side);
        }
        true
    }

    fn wall_jump_check<W: World>(&self, world: &W, side: i32) -> bool {
        // A dash straight up reaches walls further away, unless spikes there
        // point at the player.
        let straight_up = self.is_dash_attacking() && self.dash_direction == vec2(0.0, -1.0);
        let far = self.hitbox().offset(side * SUPER_WALL_JUMP_CHECK, 0);
        let distance = if straight_up && !world.spikes_in(far, Facing::from_sign(-side)) {
            SUPER_WALL_JUMP_CHECK
        } else {
            WALL_JUMP_CHECK
        };
        let wall = self.hitbox().offset(side * distance, 0);
        self.within_climb_bounds(world, side)
            && !world.unclimbable_in(wall, true)
            && world.solid_in(wall).is_some()
    }

    // Bounces, launches and damage, for the level to call

    /// Refills dashes. Returns whether any were missing.
    pub fn refill_dash(&mut self) -> bool {
        let missing = self.dashes < self.max_dashes();
        if missing {
            self.dashes = self.max_dashes();
        }
        missing
    }

    /// Uses a refill crystal. Returns false if the player did not need it.
    pub fn use_refill(&mut self, two_dashes: bool) -> bool {
        let dashes = if two_dashes { 2 } else { self.max_dashes() };
        let needed = self.dashes < dashes || self.stamina < TIRED_STAMINA;
        if needed {
            self.dashes = dashes;
            self.stamina = MAX_STAMINA;
        }
        needed
    }

    fn refill_for_bounce(&mut self) {
        if self.inventory.refills {
            self.refill_dash();
        }
        self.stamina = MAX_STAMINA;
    }

    /// Throws the player off a breaking block at `speed`. They can still jump
    /// for a moment, as after a ledge.
    pub fn throw<W: World>(&mut self, world: &mut W, speed: Vec2) {
        self.set_state(world, State::Normal);
        self.speed = speed;
        self.jump_grace = JUMP_GRACE_TIME;
    }

    fn start_bounce<W: World>(&mut self, world: &mut W, speed_y: f32, auto_time: f32) {
        self.refill_for_bounce();
        self.set_state(world, State::Normal);
        self.leave_surface();
        self.var_jump_timer = VAR_JUMP_TIME;
        self.auto_jump = true;
        self.auto_jump_timer = auto_time;
        self.speed.y = speed_y;
        self.var_jump_speed = speed_y;
    }

    /// Pops the booster that holds the player, before a bounce takes them out.
    fn release_booster<W: World>(&self, world: &mut W) -> bool {
        match self.booster {
            Some(booster) if self.state == State::Boost => {
                world.booster_released(booster);
                true
            }
            _ => false,
        }
    }

    /// Bounces off something soft whose top is at `from_y`.
    pub fn bounce<W: World>(&mut self, world: &mut W, from_y: f32) {
        if self.release_booster(world) {
            self.booster = None;
        }
        let collider = std::mem::replace(&mut self.collider, Collider::body(Shape::Standing));
        self.step_v(
            world,
            (from_y - self.position.1 as f32) as i32,
            OnHit::Ignore,
        );
        self.start_bounce(world, BOUNCE_SPEED, BOUNCE_AUTO_JUMP_TIME);
        self.collider = collider;
    }

    /// Bounces off a floor spring whose top is at `from_y`.
    pub fn super_bounce<W: World>(&mut self, world: &mut W, from_y: f32) {
        if self.release_booster(world) {
            self.booster = None;
        }
        let collider = std::mem::replace(&mut self.collider, Collider::body(Shape::Standing));
        self.move_v(world, from_y - self.position.1 as f32, OnHit::Ignore);
        self.start_bounce(world, SUPER_BOUNCE_SPEED, 0.0);
        self.speed.x = 0.0;
        self.collider = collider;
    }

    /// Bounces off a wall spring towards `direction`. `from` is the middle of
    /// its outer edge. Returns false if the player is already going faster.
    pub fn side_bounce<W: World>(&mut self, world: &mut W, direction: Facing, from: Vec2) -> bool {
        let side = direction.sign();
        if self.speed.x.abs() > SIDE_BOUNCE_SPEED && sign(self.speed.x) == side {
            return false;
        }
        let collider = std::mem::replace(&mut self.collider, Collider::body(Shape::Standing));
        self.move_v(
            world,
            (from.y - self.position.1 as f32).clamp(-4.0, 4.0),
            OnHit::Ignore,
        );
        let near_edge = self.position.0 - side * 4;
        self.move_h(world, from.x - near_edge as f32, OnHit::Ignore);
        self.start_bounce(world, BOUNCE_SPEED, 0.0);
        self.force_move_x = side;
        self.force_move_timer = SIDE_BOUNCE_FORCE_TIME;
        self.speed.x = SIDE_BOUNCE_SPEED * side as f32;
        self.collider = collider;
        true
    }

    /// Knocks the player up, and towards `direction` unless it is 0.
    pub fn rebound<W: World>(&mut self, world: &mut W, direction: i32) {
        self.speed = vec2(direction as f32 * REBOUND_SPEED_X, REBOUND_SPEED_Y);
        self.var_jump_speed = self.speed.y;
        self.var_jump_timer = REBOUND_VAR_JUMP_TIME;
        self.auto_jump = true;
        self.auto_jump_timer = 0.0;
        self.dash_attack = 0.0;
        self.glider_boost = 0.0;
        self.wall_slide_timer = WALL_SLIDE_TIME;
        self.wall_boost_timer = 0.0;
        self.low_friction_stop = LOW_FRICTION_STOP_TIME;
        self.force_move_timer = 0.0;
        self.set_state(world, State::Normal);
    }

    fn reflect_bounce<W: World>(&mut self, world: &mut W, direction: (i32, i32)) {
        if direction.0 != 0 {
            self.speed.x = direction.0 as f32 * REFLECT_BOUNCE_SPEED;
        }
        if direction.1 != 0 {
            self.speed.y = direction.1 as f32 * REFLECT_BOUNCE_SPEED;
        }
        self.auto_jump_timer = 0.0;
        self.dash_attack = 0.0;
        self.glider_boost = 0.0;
        self.wall_slide_timer = WALL_SLIDE_TIME;
        self.wall_boost_timer = 0.0;
        self.force_move_timer = 0.0;
        self.set_state(world, State::Normal);
    }

    /// Pushes the player away from the point `from`, as a feather's shell does.
    pub fn point_bounce<W: World>(&mut self, world: &mut W, from: Vec2) {
        if self.state == State::Dash {
            self.set_state(world, State::Normal);
        }
        // As in the original, this pops a booster but does not leave it.
        self.release_booster(world);
        self.refill_dash();
        self.stamina = MAX_STAMINA;
        let mut away = (self.center() + from * -1.0)
            .normalized()
            .unwrap_or(Vec2::ZERO);
        if away.y > -0.2 && away.y <= 0.4 {
            away.y = -0.2;
        }
        self.speed = away * 220.0;
        self.speed.x *= 1.5;
        if self.speed.x.abs() < 100.0 {
            let side = if self.speed.x == 0.0 {
                -self.facing.sign()
            } else {
                sign(self.speed.x)
            };
            self.speed.x = side as f32 * 100.0;
        }
    }

    fn enter_launch<W: World>(&mut self, world: &mut W, cooldown: f32) {
        self.stamina = MAX_STAMINA;
        self.dash_cooldown = cooldown;
        self.set_state(world, State::Launch);
    }

    /// Throws the player away from an explosion or bumper at `from`, and
    /// returns the direction. `snap_up` turns a mostly upward throw straight
    /// up, and `sides_only` flattens any other.
    pub fn explode_launch<W: World>(
        &mut self,
        world: &mut W,
        input: &PlayerInput,
        from: Vec2,
        snap_up: bool,
        sides_only: bool,
    ) -> Vec2 {
        self.events.push(Event::Freeze(LAUNCH_FREEZE));
        self.launch_target_x = None;
        let away = self.center() + from * -1.0;
        let mut normal = away.normalized().unwrap_or(vec2(-0.0, -1.0));
        if snap_up && normal.y <= -0.7 {
            normal = vec2(0.0, -1.0);
        } else if normal.y <= 0.65 && normal.y >= -0.55 {
            normal = vec2(sign(normal.x) as f32, 0.0);
        }
        if sides_only && normal.x != 0.0 {
            normal = vec2(sign(normal.x) as f32, 0.0);
        }
        self.speed = normal * LAUNCH_SPEED;
        if self.speed.y <= 50.0 {
            self.speed.y = self.speed.y.min(-150.0);
            self.auto_jump = true;
        }
        if self.speed.x != 0.0 {
            // Holding the way of the throw makes it stronger. The timer gives
            // a player who is a tick late the same boost.
            if input.move_x() == sign(self.speed.x) {
                self.launch_boost_timer = 0.0;
                self.speed.x *= 1.2;
            } else {
                self.launch_boost_timer = 0.01;
                self.launch_boost_speed = self.speed.x * 1.2;
            }
        }
        if self.inventory.refills {
            self.refill_dash();
        }
        self.enter_launch(world, DASH_COOLDOWN);
        normal
    }

    pub(crate) fn start_thinking<W: World>(&mut self, world: &mut W) {
        self.set_state(world, State::ThinkForABit);
    }

    pub(crate) fn start_wake_up<W: World>(&mut self, world: &mut W) {
        self.set_state(world, State::WakeUp);
        self.speed = Vec2::ZERO;
    }

    pub(crate) fn start_attract<W: World>(&mut self, world: &mut W, target: Vec2) {
        self.attract_target = vec2(target.x.round_ties_even(), target.y.round_ties_even());
        self.set_state(world, State::Attract);
    }

    pub(crate) fn at_attract_target(&self) -> bool {
        self.state == State::Attract && self.exact_position() == self.attract_target
    }

    fn update_attract<W: World>(&mut self, world: &mut W) -> State {
        let at = self.exact_position();
        let target = self.attract_target;
        if (target - at).length() <= 1.5 {
            self.set_position((target.x as i32, target.y as i32));
            self.remainder = Vec2::ZERO;
        } else {
            self.move_to(world, approach_point(at, target, 200.0 * self.step));
        }
        State::Attract
    }

    /// The sideways shove from the chapter 6 boss.
    pub fn boss_push_launch<W: World>(&mut self, world: &mut W, direction: Facing) {
        self.launch_target_x = None;
        self.speed = vec2(0.9 * direction.sign() as f32 * LAUNCH_SPEED, -150.0);
        self.auto_jump = true;
        self.refill_dash();
        self.enter_launch(world, 0.28);
    }

    /// The throw from a Badeline orb, which also drifts towards `at_x`.
    pub fn badeline_launch<W: World>(&mut self, world: &mut W, at_x: f32) {
        self.launch_target_x = Some(at_x);
        self.speed = vec2(0.0, -330.0);
        self.auto_jump = true;
        self.drop_held(world);
        self.refill_dash();
        self.enter_launch(world, DASH_COOLDOWN);
    }

    /// Puts the player into a booster, which dashes when told to or after a
    /// quarter of a second. `center` is the middle of the booster's circle, two
    /// pixels below its position.
    pub fn boost<W: World>(&mut self, world: &mut W, booster: BoosterId, center: Vec2, red: bool) {
        self.set_state(world, State::Boost);
        self.speed = Vec2::ZERO;
        self.boost_target = center;
        self.boost_red = red;
        self.booster = Some(booster);
        self.last_booster = Some(booster);
    }

    /// Uses a feather, or renews the flight of a player who already has one.
    pub fn start_flight<W: World>(&mut self, world: &mut W) {
        self.stamina = MAX_STAMINA;
        if self.state == State::Fly {
            self.fly_timer = FLY_TIME;
        } else {
            self.set_state(world, State::Fly);
        }
    }

    /// Blows the player along by `amount` pixels, which is a tenth of the
    /// wind's speed times the length of the tick.
    pub fn wind_move<W: World>(&mut self, world: &mut W, amount: Vec2) {
        if self.just_respawned
            || self.no_wind_timer > 0.0
            || !self.in_control()
            || matches!(self.state, State::Boost | State::Dash | State::SummitLaunch)
        {
            return;
        }
        let bounds = world.bounds();
        let side = sign(amount.x);
        if side != 0 && self.state != State::Climb {
            self.wind_timeout = 0.2;
            self.wind_direction.x = side as f32;
            // A nearby wall shelters the player without changing the wind pose.
            if !self.hits(world, -side * WIND_WALL_DISTANCE, 0) {
                let mut x = amount.x;
                if self.is_ducking() && self.on_ground {
                    x = 0.0;
                }
                // The wind never carries the player out of the room.
                let exact = f64::from(self.exact_position().x);
                let area = self.collider.area((0, 0));
                x = if x < 0.0 {
                    x.max((f64::from(bounds.x) - (exact + f64::from(area.x))) as f32)
                } else {
                    x.min((f64::from(bounds.right()) - (exact + f64::from(area.right()))) as f32)
                };
                self.move_h(world, x, OnHit::Ignore);
            }
        }

        let mut y = amount.y;
        if y == 0.0 {
            return;
        }
        self.wind_timeout = 0.2;
        self.wind_direction.y = y.signum();
        if self.hitbox().bottom() <= bounds.y
            || (self.speed.y >= 0.0 && self.ground_below(world, 1))
        {
            return;
        }
        if self.state == State::Climb {
            // Only a wind from above moves a climber.
            if y < 0.0 || self.climb_no_move_timer > 0.0 {
                return;
            }
            y *= CLIMB_WIND_MULT;
        }
        self.wind_moved_up |= y < 0.0;
        self.move_v(world, y, OnHit::Ignore);
    }

    /// Stops the player at the left or right edge of the room.
    pub fn hit_bounds_h<W: World>(&mut self, world: &mut W) {
        self.speed.x = 0.0;
        self.end_red_dash_at_bounds(world);
    }

    /// Stops the player at the top or bottom edge of the room.
    pub fn hit_bounds_v<W: World>(&mut self, world: &mut W) {
        self.speed.y = 0.0;
        self.end_red_dash_at_bounds(world);
    }

    fn end_red_dash_at_bounds<W: World>(&mut self, world: &mut W) {
        if self.state == State::RedDash {
            self.set_state(world, State::Normal);
        }
    }

    /// Kills the player and knocks the body along `direction`, which may be
    /// zero. Returns false if the player was already dead or is invincible. On
    /// true, a booster that was carrying the player should reset. The body
    /// drops what it holds on the next update, or at once if the level calls
    /// [`Player::drop_held`].
    ///
    /// Keep calling [`Player::update`] until [`Death::finished`], then replace
    /// the player with [`Player::respawning`].
    pub fn die(&mut self, direction: Vec2) -> bool {
        !self.assists.invincible && self.kill(direction)
    }

    /// As [`Player::die`], for what kills even the invincible, such as a retry
    /// from the pause menu.
    pub fn kill(&mut self, direction: Vec2) -> bool {
        if self.state == State::Dead {
            return false;
        }
        self.speed = Vec2::ZERO;
        self.died_in = self.state;
        self.state = State::Dead;
        self.death = Some(Death::new(self.place(), direction, self.facing));
        true
    }

    // Room transitions

    /// Prepares the player to leave through the top of the room.
    pub fn before_up_transition<W: World>(&mut self, world: &mut W) {
        self.speed.x = 0.0;
        if !self.keeps_state_between_rooms() {
            self.speed.y = JUMP_SPEED;
            self.var_jump_speed = JUMP_SPEED;
            let next = if self.state == State::SummitLaunch {
                State::SummitLand
            } else {
                State::Normal
            };
            self.set_state(world, next);
            self.auto_jump = true;
            self.auto_jump_timer = 0.0;
            self.var_jump_timer = VAR_JUMP_TIME;
        }
        self.dash_cooldown = DASH_COOLDOWN;
    }

    /// Prepares the player to leave through the bottom of the room.
    pub fn before_down_transition<W: World>(&mut self, world: &mut W) {
        if !self.keeps_state_between_rooms() {
            self.set_state(world, State::Normal);
            if self.speed.y < 0.0 {
                self.speed.y = 0.0;
            }
            self.auto_jump = false;
            self.var_jump_timer = 0.0;
        }
    }

    fn keeps_state_between_rooms(&self) -> bool {
        matches!(self.state, State::RedDash | State::Fly)
    }

    /// Moves towards `target` by one tick of a transition. Returns true on
    /// arrival.
    pub fn transition_to<W: World>(&mut self, world: &mut W, target: (i32, i32)) -> bool {
        self.move_towards_x(world, target.0 as f32, 60.0 * self.step);
        let exact = self.exact_position();
        let y = approach(exact.y, target.1 as f32, 60.0 * self.step);
        self.move_v(world, y - exact.y, OnHit::Ignore);
        self.update_carry(world);
        let arrived = self.position == target;
        if arrived {
            self.remainder = Vec2::ZERO;
            // Going through an integer also drops the sign of a zero.
            self.speed.x = self.speed.x.round_ties_even() as i32 as f32;
            self.speed.y = self.speed.y.round_ties_even() as i32 as f32;
        }
        arrived
    }

    /// Settles the player into a new room, once the transition is over.
    pub fn after_transition(&mut self) {
        self.wall_slide_timer = WALL_SLIDE_TIME;
        self.jump_grace = 0.0;
        self.force_move_timer = 0.0;
        self.muffle_landing = true;
        self.refill_dash();
        self.stamina = MAX_STAMINA;
    }

    // Moving platforms

    /// Whether a solid at `area` carries the player, who may stand on it,
    /// cling to it or slide down it with grab held.
    pub fn is_riding_solid(&self, area: Rect) -> bool {
        self.rides_solid_in(self.state, area)
    }

    /// As [`Player::is_riding_solid`], for someone who has died in this tick. The
    /// original's death locks the state they were in, and takes them out of the
    /// room only before the next tick, so until then `Solid.HasPlayerRider` still
    /// finds them. Always false for the living. Whoever asks must not ask on a
    /// later tick, as the body keeps its place.
    pub fn was_riding_solid(&self, area: Rect) -> bool {
        self.state == State::Dead && self.rides_solid_in(self.died_in, area)
    }

    fn rides_solid_in(&self, state: State, area: Rect) -> bool {
        let (x, y) = match state {
            State::DreamDash => (0, 0),
            State::Climb | State::Squash => (self.facing.sign(), 0),
            _ if self.climb_trigger_dir != 0 => (self.climb_trigger_dir, 0),
            _ => (0, 1),
        };
        self.hitbox().offset(x, y).overlaps(area)
    }

    pub fn is_riding_jump_through(&self, platform: impl JumpThrough) -> bool {
        !matches!(self.state, State::Climb | State::DreamDash)
            && self.speed.y >= 0.0
            && platform.overlaps(self.hitbox().offset(0, 1))
            && !platform.overlaps(self.hitbox())
    }

    /// Carries or pushes the player as a solid that covered `was` moves by
    /// `pixels`. Call this for one axis at a time, with the solid left out of
    /// `world`. A player pushed into a gap too small to fit dies, and should
    /// then not be updated until the next tick.
    pub fn solid_moved<W: World>(
        &mut self,
        world: &mut W,
        input: &PlayerInput,
        was: Rect,
        pixels: (i32, i32),
        lift_speed: Vec2,
    ) {
        if self.state == State::Dead {
            return;
        }
        let now = was.offset(pixels.0, pixels.1);
        let riding = self.is_riding_solid(was);
        let side = pixels.0.signum();
        // A player running the same way just above the solid's leading edge
        // drops onto it instead of being pushed.
        if side != 0
            && !riding
            && input.move_x() == side
            && sign(self.speed.x) == side
            && now.offset(0, -1).overlaps(self.hitbox())
        {
            // The solid has not moved yet, but `world` leaves it out.
            if self.hitbox().offset(0, 1).overlaps(was) {
                self.remainder.y = 0.0;
            } else {
                self.move_v(world, 1.0, OnHit::Ignore);
            }
        }
        let hitbox = self.hitbox();
        if self.state == State::DreamDash {
            // Nothing pushes a dream dash, but the block it is in carries it.
            if !riding {
                return;
            }
            self.move_naively(vec2(pixels.0 as f32, pixels.1 as f32));
        } else if hitbox.overlaps(now) {
            // Drops what is left of a pixel, as the original does.
            let gap = |place: f32, edge: i32, solid: i32| (place + (edge - solid) as f32) as i32;
            let (area, place) = (self.collider.area((0, 0)), self.place());
            let x = match side {
                1 => pixels.0 - gap(place.x, area.x, was.right()),
                -1 => pixels.0 - gap(place.x, area.right(), was.x),
                _ => 0,
            };
            let y = match pixels.1.signum() {
                1 => pixels.1 - gap(place.y, area.y, was.bottom()),
                -1 => pixels.1 - gap(place.y, area.bottom(), was.y),
                _ => 0,
            };
            self.step_h(world, x, OnHit::Squish(now));
            self.step_v(world, y, OnHit::Squish(now));
        } else if riding {
            self.step_h(world, pixels.0, OnHit::Ignore);
            self.step_v(world, pixels.1, OnHit::Ignore);
        } else {
            return;
        }
        self.set_lift_speed(lift_speed);
    }

    /// As [`Player::solid_moved`], for a jump-through platform. Only its top
    /// pushes, and sideways moves give no lift.
    pub fn jump_through_moved<W: World>(
        &mut self,
        world: &mut W,
        was: impl JumpThrough,
        pixels: (i32, i32),
        lift_speed: Vec2,
    ) {
        if self.state == State::Dead {
            return;
        }
        let hitbox = self.hitbox();
        let y = if self.is_riding_jump_through(was) {
            self.step_h(world, pixels.0, OnHit::Ignore);
            pixels.1
        } else if self.state != State::DreamDash
            && pixels.1 < 0
            && was.overlaps(hitbox.offset(-pixels.0, -pixels.1))
            && !was.overlaps(hitbox)
        {
            let feet = self.place().y + self.collider.area((0, 0)).bottom() as f32;
            ((was.top() + pixels.1) as f32 - feet) as i32
        } else {
            return;
        };
        if y != 0 {
            self.step_v(world, y, OnHit::Ignore);
            self.set_lift_speed(lift_speed);
        }
    }

    /// Sets the speed that a jump taken in the next few ticks inherits.
    pub fn set_lift_speed(&mut self, speed: Vec2) {
        self.lift_speed = speed;
        if speed != Vec2::ZERO {
            self.last_lift_speed = speed;
            self.lift_timer = LIFT_GRACE_TIME;
        }
    }

    fn current_lift_speed(&self) -> Vec2 {
        if self.lift_speed == Vec2::ZERO {
            self.last_lift_speed
        } else {
            self.lift_speed
        }
    }

    fn lift_boost(&self) -> Vec2 {
        let lift = self.current_lift_speed();
        vec2(
            lift.x.clamp(-LIFT_X_CAP, LIFT_X_CAP),
            lift.y.clamp(LIFT_Y_CAP, 0.0),
        )
    }

    // Collision checks

    /// Whether the player would touch a solid if moved by this much.
    fn hits<W: World>(&self, world: &W, x: i32, y: i32) -> bool {
        world.solid_in(self.hitbox().offset(x, y)).is_some()
    }

    fn ground_below<W: World>(&self, world: &W, distance: i32) -> bool {
        ground_below(world, self.hitbox(), distance)
    }

    fn can_unduck<W: World>(&self, world: &W) -> bool {
        !self.is_ducking() || world.solid_in(self.area_as(Shape::Standing)).is_none()
    }

    fn within_climb_bounds<W: World>(&self, world: &W, side: i32) -> bool {
        let reach = self.hitbox().offset(side * CLIMB_CHECK, 0);
        reach.x >= world.bounds().x && reach.right() < world.bounds().right()
    }

    /// Whether the wall on `side` can be grabbed. The original looks for slick
    /// surfaces on the side the player faces, even when that is the other one.
    fn climb_check<W: World>(&self, world: &W, side: i32, y: i32) -> bool {
        let ahead = self.facing.sign() * CLIMB_CHECK;
        self.within_climb_bounds(world, side)
            && !world.unclimbable_in(self.hitbox().offset(ahead, y), false)
            && self.hits(world, side * CLIMB_CHECK, y)
    }

    /// Whether the hands, near the top of the hitbox, have no wall to hold.
    fn slips<W: World>(&self, world: &W, y: i32) -> bool {
        let hitbox = self.hitbox();
        let x = match self.facing {
            Facing::Right => hitbox.right(),
            Facing::Left => hitbox.x - 1,
        };
        let point = Rect::new(x, hitbox.y + 4 + y, 1, 1);
        // The original adds `y` to the second point twice over.
        world.solid_in(point).is_none() && world.solid_in(point.offset(0, y - 4)).is_none()
    }

    fn dash_correct_blocked<W: World>(&self, world: &W, x: i32, y: i32) -> bool {
        let at = self.place() + vec2(x as f32, y as f32);
        world.ledge_blocked_for(
            self.hurtbox().offset(x, y),
            self.hurt_collider().at(at),
            self.facing,
        )
    }

    fn water_at<W: World>(&self, world: &W, y: i32) -> bool {
        world.water_in(self.hitbox().offset(0, y)).is_some()
    }

    /// Whether the player is deep enough in water to swim.
    fn in_water<W: World>(&self, world: &W) -> bool {
        self.water_at(world, -8) && self.water_at(world, 0)
    }

    // Movement

    fn move_h<W: World>(&mut self, world: &mut W, amount: f32, on_hit: OnHit) -> bool {
        self.remainder.x += amount;
        let pixels = self.remainder.x.round_ties_even();
        self.remainder.x -= pixels;
        self.step_h(world, pixels as i32, on_hit)
    }

    fn move_v<W: World>(&mut self, world: &mut W, amount: f32, on_hit: OnHit) -> bool {
        self.remainder.y += amount;
        let pixels = self.remainder.y.round_ties_even();
        self.remainder.y -= pixels;
        self.step_v(world, pixels as i32, on_hit)
    }

    /// A step of the walk into the room, or its end: close to the spawn point,
    /// or at a wall, the player is put there.
    fn walk_in<W: World>(&mut self, world: &mut W, to: (i32, i32)) -> Routine {
        let ahead = self.hitbox().offset(self.facing.sign(), 0);
        if (self.position.0 - to.0).abs() > 2 && world.solid_in(ahead).is_none() {
            self.move_towards_x(world, to.0 as f32, WALK_IN_SPEED * self.step);
            return Routine::WalkingIn { to };
        }
        // The part of a pixel still to be moved stays, as in the original.
        self.position = to;
        Routine::WalkInResting(WALK_IN_REST_TIME)
    }

    /// Rises through whatever is there, and flies on by itself from above their place.
    fn jump_in(&mut self, to: (i32, i32), y: f32) -> Routine {
        if y > to.1 as f32 - JUMP_IN_ABOVE {
            // The game's runtime works this out in double precision and rounds the sum.
            let rise = f64::from(JUMP_IN_RISE_SPEED) * f64::from(self.step);
            let y = (f64::from(y) + rise) as f32;
            self.set_place(vec2(self.position.0 as f32, y));
            return Routine::JumpInRising { to, y };
        }
        self.set_position((self.position.0, y.round_ties_even() as i32));
        self.speed.y = JUMP_IN_SPEED;
        self.slow_jump_in(to)
    }

    fn slow_jump_in(&mut self, to: (i32, i32)) -> Routine {
        if self.speed.y < 0.0 {
            self.pull_jump_in();
            return Routine::JumpInSlowing { to };
        }
        self.speed.y = 0.0;
        let wait = JUMP_IN_HANG_TIME;
        Routine::JumpInHanging { to, wait }
    }

    fn pull_jump_in(&mut self) {
        let pull = f64::from(self.step) * f64::from(JUMP_IN_GRAVITY);
        self.speed.y = (f64::from(self.speed.y) + pull) as f32;
    }

    fn move_towards_x<W: World>(&mut self, world: &mut W, target: f32, step: f32) {
        let x = self.exact_position().x;
        self.move_h(world, approach(x, target, step) - x, OnHit::Ignore);
    }

    fn move_towards_y<W: World>(&mut self, world: &mut W, target: f32, step: f32) {
        let y = self.exact_position().y;
        self.move_v(world, approach(y, target, step) - y, OnHit::Ignore);
    }

    /// A scene moves the player vertically, stopping at solids.
    pub(crate) fn move_vertical<W: World>(&mut self, world: &mut W, amount: f32) {
        self.move_v(world, amount, OnHit::Ignore);
    }

    /// Moves to an exact position, stopping at solids.
    pub(crate) fn move_to<W: World>(&mut self, world: &mut W, to: Vec2) {
        self.move_h(world, to.x - self.exact_position().x, OnHit::Ignore);
        self.move_v(world, to.y - self.exact_position().y, OnHit::Ignore);
    }

    /// Moves through everything.
    pub(crate) fn move_naively(&mut self, amount: Vec2) {
        self.remainder += amount;
        let pixels = vec2(
            self.remainder.x.round_ties_even(),
            self.remainder.y.round_ties_even(),
        );
        self.position.0 += pixels.x as i32;
        self.position.1 += pixels.y as i32;
        self.remainder += pixels * -1.0;
    }

    /// Moves pixel by pixel. Returns true if something stopped the player.
    fn step_h<W: World>(&mut self, world: &mut W, pixels: i32, on_hit: OnHit) -> bool {
        let target = (self.position.0 + pixels, self.position.1);
        let step = pixels.signum();
        for _ in 0..pixels.abs() {
            if let Some(solid) = world.solid_in(self.hitbox().offset(step, 0)) {
                self.remainder.x = 0.0;
                match on_hit {
                    OnHit::Ignore => {}
                    OnHit::Collide => self.collide_h(world, solid, (step, 0)),
                    OnHit::Squish(pusher) => self.squish(world, target, pusher),
                }
                return true;
            }
            self.position.0 += step;
        }
        false
    }

    /// As [`Player::step_h`]. Jump-through platforms stop only falls.
    fn step_v<W: World>(&mut self, world: &mut W, pixels: i32, on_hit: OnHit) -> bool {
        let target = (self.position.0, self.position.1 + pixels);
        let step = pixels.signum();
        for _ in 0..pixels.abs() {
            let solid = world.solid_in(self.hitbox().offset(0, step));
            if solid.is_some() || (step > 0 && world.jump_through_below(self.hitbox(), 1)) {
                self.remainder.y = 0.0;
                match on_hit {
                    OnHit::Ignore => {}
                    OnHit::Collide => self.collide_v(world, solid, (0, step)),
                    OnHit::Squish(pusher) => self.squish(world, target, pusher),
                }
                return true;
            }
            self.position.1 += step;
        }
        false
    }

    fn collide_h<W: World>(&mut self, world: &mut W, solid: SolidId, direction: (i32, i32)) {
        let side = sign(self.speed.x);
        self.dash_can_turn = false;
        if self.state == State::Fly {
            self.speed.x = self.flight_bounce(self.speed.x);
            return;
        }
        let red = self.state == State::RedDash;
        if self.is_dash_attacking() && direction.0 == sign(self.dash_direction.x) {
            match world.dashed_into(solid, direction) {
                DashCollision::Normal | DashCollision::StopRed => {}
                DashCollision::Stop if !red => {}
                _ if red => return,
                DashCollision::Rebound => return self.rebound(world, -side),
                DashCollision::Bounce => return self.reflect_bounce(world, (-side, 0)),
                DashCollision::Stop | DashCollision::Ignore => return,
            }
        }
        if self.state == State::Dash || red {
            // Duck under a low ceiling.
            if self.on_ground
                && world
                    .solid_in(self.area_as(Shape::Ducking).offset(side, 0))
                    .is_none()
            {
                self.set_ducking(true);
                return;
            }
            // Step around a corner that a level dash only just clips.
            if self.speed.y == 0.0 && self.speed.x != 0.0 {
                for distance in 1..=DASH_CORNER_CORRECTION {
                    for way in [1, -1] {
                        let y = distance * way;
                        if !self.hits(world, side, y)
                            && self.hits(world, side, y - way)
                            && !self.dash_correct_blocked(world, side, y)
                        {
                            self.step_v(world, y, OnHit::Ignore);
                            self.step_h(world, side, OnHit::Ignore);
                            return;
                        }
                    }
                }
            }
        }
        if self.enters_dream_block(world, (side, 0)) {
            return self.start_dream_dash(world);
        }
        if self.wall_speed_timer <= 0.0 {
            self.wall_speed = self.speed.x;
            self.wall_speed_timer = WALL_SPEED_RETENTION_TIME;
        }
        world.collided(solid, direction);
        self.speed.x = 0.0;
        self.dash_attack = 0.0;
        self.glider_boost = 0.0;
        if red {
            self.set_state(world, State::Squash);
        }
    }

    /// The speed of a flight after a wall. Near its end nothing bounces.
    fn flight_bounce(&mut self, speed: f32) -> f32 {
        if self.fly_timer < FLY_END_NO_BOUNCE_TIME {
            0.0
        } else {
            self.audio_cues
                .push(Cue::Player("event:/game/06_reflection/feather_state_bump"));
            speed * FLY_WALL_BOUNCE
        }
    }

    fn start_dream_dash<W: World>(&mut self, world: &mut W) {
        self.set_state(world, State::DreamDash);
        self.dash_attack = 0.0;
        self.glider_boost = 0.0;
    }

    /// `solid` is `None` when a jump-through platform stopped the fall.
    fn collide_v<W: World>(
        &mut self,
        world: &mut W,
        solid: Option<SolidId>,
        direction: (i32, i32),
    ) {
        self.dash_can_turn = false;
        match self.state {
            State::Fly => {
                self.speed.y = self.flight_bounce(self.speed.y);
                return;
            }
            State::Swim => {
                self.speed.y = 0.0;
                return;
            }
            _ => {}
        }
        let red = self.state == State::RedDash;
        if self.is_dash_attacking()
            && direction.1 == sign(self.dash_direction.y)
            // Without a solid, a jump-through platform is what stopped them.
            && let Some(platform) = solid.or_else(|| {
                let hitbox = self.hitbox();
                world.jump_through_entered(hitbox, hitbox.offset(0, direction.1))
            })
        {
            match world.dashed_into(platform, direction) {
                DashCollision::Normal => {}
                _ if red => return,
                DashCollision::Stop | DashCollision::StopRed => {}
                DashCollision::Rebound => return self.rebound(world, 0),
                DashCollision::Bounce => {
                    return self.reflect_bounce(world, (0, -sign(self.speed.y)));
                }
                DashCollision::Ignore => return,
            }
        } else if let Some(solid) = solid
            && self.state == State::SummitLaunch
            && world.dashed_into(solid, direction) != DashCollision::Normal
        {
            // A summit launch breaks what a dash would, and keeps its speed.
            return;
        }
        // Moving left or straight tries the left side, then moving right or
        // straight tries the right.
        let sides = [(-1, self.speed.x <= 0.01), (1, self.speed.x >= -0.01)];
        let sides = sides
            .into_iter()
            .filter_map(|(side, allowed)| allowed.then_some(side));
        if self.speed.y > 0.0 {
            // A downward dash slips past the edge of a platform.
            if (self.state == State::Dash || red) && !self.dash_started_on_ground {
                for x in sides.flat_map(|side| (1..=DASH_CORNER_CORRECTION).map(move |i| i * side))
                {
                    if !ground_below(world, self.hitbox().offset(x, 0), 1) {
                        self.step_h(world, x, OnHit::Ignore);
                        self.step_v(world, 1, OnHit::Ignore);
                        return;
                    }
                }
            }
            if self.enters_dream_block(world, (0, 1)) {
                return self.start_dream_dash(world);
            }
            self.slide_diagonal_dash();
            if self.state != State::Climb {
                self.events.push(Event::Landed(self.speed.y));
            }
        } else if self.speed.y < 0.0 {
            // A jump slips past the corner of a ceiling.
            let straight_dash = self.is_dash_attacking() && self.speed.x.abs() < 0.01;
            let reach = if straight_dash {
                DASHING_UPWARD_CORNER_CORRECTION
            } else {
                UPWARD_CORNER_CORRECTION
            };
            for x in sides.flat_map(|side| (1..=reach).map(move |i| i * side)) {
                if !self.hits(world, x, -1) {
                    self.position.0 += x;
                    self.position.1 -= 1;
                    return;
                }
            }
            if self.var_jump_timer < CEILING_VAR_JUMP {
                self.var_jump_timer = 0.0;
            }
            if self.enters_dream_block(world, (0, -1)) {
                return self.start_dream_dash(world);
            }
        }
        if let Some(solid) = solid {
            world.collided(solid, direction);
        }
        self.dash_attack = 0.0;
        self.glider_boost = 0.0;
        self.speed.y = 0.0;
        if red {
            self.set_state(world, State::Squash);
        }
    }

    /// Looks for room to duck or shift out of the way, and dies if there is
    /// none. `target` is where the push would have ended.
    fn squish<W: World>(&mut self, world: &mut W, target: (i32, i32), pusher: Rect) {
        let free = |world: &W, area: Rect| world.solid_in(area).is_none() && !area.overlaps(pusher);
        let start = self.position;
        let ducked = !self.is_ducking() && self.state != State::Climb;
        if ducked {
            self.set_ducking(true);
            for position in [start, target] {
                self.position = position;
                if free(world, self.hitbox()) {
                    return;
                }
            }
            self.position = start;
        }
        for from in [start, target] {
            for x in 0..=3 {
                for y in 0..=5 {
                    for (x, y) in [(x, y), (x, -y), (-x, y), (-x, -y)] {
                        self.position = (from.0 + x, from.1 + y);
                        if (x, y) != (0, 0) && free(world, self.hitbox()) {
                            // The pusher does not stop the player standing up.
                            if ducked && self.can_unduck(world) {
                                self.set_ducking(false);
                            }
                            return;
                        }
                    }
                }
            }
        }
        self.position = start;
        if self.die(Vec2::ZERO) {
            self.drop_held(world);
        }
    }
}

fn ground_below<W: World>(world: &W, hitbox: Rect, distance: i32) -> bool {
    world.solid_in(hitbox.offset(0, distance)).is_some()
        || world.jump_through_below(hitbox, distance)
}

fn count_down(timer: &mut f32, step: f32) {
    if *timer > 0.0 {
        *timer -= step;
    }
}

const fn away(direction: i32) -> Facing {
    if direction < 0 {
        Facing::Left
    } else {
        Facing::Right
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cue {
    Player(&'static str),
    AtFeet(&'static str),
}

pub(crate) fn death_sound(golden: bool) -> &'static str {
    if golden {
        "event:/new_content/char/madeline/death_golden"
    } else {
        "event:/char/madeline/death"
    }
}

#[derive(Default)]
pub(crate) struct AimSound(u8);

impl AimSound {
    fn change(&mut self, aim: Vec2) -> Option<u8> {
        let octant = (aim.angle() / std::f32::consts::FRAC_PI_4).round_ties_even() as i32;
        let index = 1 + octant.rem_euclid(8) as u8;
        let previous = std::mem::replace(&mut self.0, index);
        (previous != 0 && previous != index).then_some(index)
    }

    pub fn play(
        &mut self,
        audio: &mut crate::audio::Audio,
        player: &Player,
        input: &PlayerInput,
    ) -> crate::audio::Result<()> {
        if let Some(index) = self.change(input.dash_aim(player.facing)) {
            let at = player.center();
            audio.play(
                "event:/game/general/assist_dash_aim",
                Some((at.x, at.y)),
                &[("dash_direction", f32::from(index))],
            )?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct IdleSounds {
    interruptible: Option<crate::audio::Sound>,
    #[cfg(test)]
    random: Option<crate::runtime::Random>,
}

impl IdleSounds {
    pub fn stop(&mut self, audio: &crate::audio::Audio) {
        if let Some(sound) = self.interruptible.take() {
            audio.stop(sound, crate::audio::Stop::Cut);
        }
    }

    fn event(backpack: bool, clip: &str) -> Option<&'static str> {
        match (backpack, clip) {
            (true, "idleB") => Some("event:/char/madeline/idle_scratch"),
            (true, "idleC") => Some("event:/char/madeline/idle_sneeze"),
            (false, "idleA") => Some("event:/char/madeline/idle_crackknuckles"),
            _ => None,
        }
    }

    #[cfg(test)]
    fn choose(&mut self, backpack: bool, hot: bool) -> Option<&'static str> {
        let random = self.random.get_or_insert_with(|| crate::runtime::Random::new(1));
        Self::event(backpack, crate::player_render::choose_idle(random, backpack, hot)?)
    }

    pub fn frame_changed(
        &mut self,
        audio: &mut crate::audio::Audio,
        player: &Player,
        change: &crate::player_render::FrameChange,
        backpack: bool,
        raining: f32,
    ) -> crate::audio::Result<()> {
        if change.frame == 0
            && let Some(event) = Self::event(backpack, &change.animation)
        {
            let at = player.center();
            let sound = audio.play(event, Some((at.x, at.y)), &[("raining", raining)])?;
            self.interruptible = backpack.then_some(sound);
        } else if change.animation == "idle" {
            // A natural return lets the one-shot finish. Only leaving the
            // fidget for a non-idle motion interrupts it.
            self.interruptible = None;
        } else if !change.animation.starts_with("idle")
            && let Some(sound) = self.interruptible.take()
        {
            audio.stop(sound, crate::audio::Stop::Fade);
        }
        Ok(())
    }
}

#[cfg(test)]
mod cue_tests {
    use super::*;

    #[test]
    fn dream_jump_replaces_jump_and_lift_adds_an_independent_cue() {
        let mut player = Player::new((0, 0), Inventory::default());
        let mut input = PlayerInput::default();
        player.jump(&mut input);
        assert_eq!(player.jump_sound(), "jump");
        assert!(player.take_cues().is_empty());
        player.dream_jump = true;
        player.set_lift_speed(vec2(0.0, -130.0));
        player.jump(&mut input);
        assert_eq!(player.jump_sound(), "jump_dreamblock");
        assert_eq!(
            player.take_cues(),
            [Cue::Player("event:/char/madeline/jump_assisted")]
        );
        assert!(player.take_cues().is_empty());
        assert_eq!(player.take_events(), [Event::Jumped(Jump::Normal); 2]);
        assert!(death_sound(true).ends_with("death_golden"));
        assert!(death_sound(false).ends_with("/death"));
    }

    #[test]
    fn idle_choices_respect_the_sprite_and_temperature() {
        let mut idle = IdleSounds::default();
        for (backpack, hot, expected) in [
            (true, false, vec!["idle_scratch", "idle_sneeze"]),
            (true, true, vec!["idle_scratch"]),
            (false, false, vec!["idle_crackknuckles"]),
        ] {
            let mut heard: Vec<_> = (0..1000)
                .filter_map(|_| idle.choose(backpack, hot))
                .map(|path| path.rsplit('/').next().unwrap())
                .collect();
            heard.sort_unstable();
            heard.dedup();
            assert_eq!(heard, expected);
        }
    }

    #[test]
    fn aim_only_sounds_on_changes_and_flight_only_on_a_bounce() {
        let mut aim = AimSound::default();
        assert_eq!(aim.change(vec2(1.0, 0.0)), None);
        assert_eq!(aim.change(vec2(1.0, 0.0)), None);
        assert_eq!(aim.change(vec2(0.0, -1.0)), Some(7));
        assert_eq!(aim.change(vec2(-1.0, 1.0)), Some(4));
        let mut player = Player::new((0, 0), Inventory::default());
        player.flight_bounce(10.0);
        assert!(player.take_cues().is_empty());
        player.fly_timer = FLY_END_NO_BOUNCE_TIME;
        player.flight_bounce(10.0);
        assert_eq!(
            player.take_cues(),
            [Cue::Player("event:/game/06_reflection/feather_state_bump")]
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A room of plain rectangles.
    ///
    /// The jump heights, climb time, climb-jump speed, slide speed, float
    /// height, and the figures for carrying, wall boosters, the summit launch
    /// and the dash assists below were read from the original's own `Player`, run on the same
    /// rooms and inputs.
    #[derive(Default)]
    struct Room {
        solids: Vec<Rect>,
        jump_throughs: Vec<Rect>,
        water: Vec<Rect>,
        lift_speed: Vec2,
        dash_result: Option<DashCollision>,
        /// Whatever the player dashed into, and which way.
        dashed: Vec<(SolidId, (i32, i32))>,
        /// The one solid that is also a dream block.
        dream_block: Option<SolidId>,
        left_dream_block: bool,
        dashed_from: Option<BoosterId>,
        space: bool,
        holdable: Option<Holdable>,
        released: Option<Vec2>,
        wall_booster: Option<Rect>,
    }

    impl World for Room {
        fn bounds(&self) -> Rect {
            Rect::new(0, 0, 320, 184)
        }

        fn solid_in(&self, area: Rect) -> Option<SolidId> {
            let hit = self.solids.iter().position(|solid| solid.overlaps(area))?;
            Some(SolidId(hit as u32))
        }

        fn solid(&self, id: SolidId) -> Option<Solid> {
            let area = self.solids.get(id.0 as usize)?;
            Some(Solid {
                position: (area.x, area.y),
                lift_speed: self.lift_speed,
            })
        }

        fn jump_throughs_in(&self, area: Rect) -> Vec<Rect> {
            self.jump_throughs
                .iter()
                .copied()
                .filter(|platform| platform.overlaps(area))
                .collect()
        }

        fn water_in(&self, area: Rect) -> Option<Rect> {
            self.water
                .iter()
                .copied()
                .find(|water| water.overlaps(area))
        }

        fn jump_through_entered(&self, from: Rect, to: Rect) -> Option<SolidId> {
            let mut platforms = self.jump_throughs.iter();
            let index = platforms.position(|it| it.overlaps(to) && !it.overlaps(from))?;
            Some(SolidId(FIRST_JUMP_THROUGH + index as u32))
        }

        fn dashed_into(&mut self, id: SolidId, direction: (i32, i32)) -> DashCollision {
            self.dashed.push((id, direction));
            self.dash_result.unwrap_or(DashCollision::Normal)
        }

        fn dream_block_in(&self, area: Rect) -> Option<SolidId> {
            let id = self.dream_block?;
            self.solids[id.0 as usize].overlaps(area).then_some(id)
        }

        fn solid_besides_dream_in(&self, area: Rect) -> bool {
            let dream = self.dream_block.map(|id| id.0 as usize);
            let mut solids = self.solids.iter().enumerate();
            solids.any(|(id, solid)| Some(id) != dream && solid.overlaps(area))
        }

        fn left_dream_block(&mut self, _: SolidId) {
            self.left_dream_block = true;
        }

        fn booster_dashed(&mut self, id: BoosterId, _: Vec2) {
            self.dashed_from = Some(id);
        }

        fn space(&self) -> bool {
            self.space
        }

        fn pick_up(&mut self, area: Rect) -> Option<Holdable> {
            let found = self.holdable?;
            let (x, y) = (found.position.x as i32, found.position.y as i32);
            let reach = Rect::new(x - 8, y - 16, 16, 22);
            reach.overlaps(area).then_some(found)
        }

        fn carry(&mut self, _: HoldableId, position: Vec2) {
            self.holdable.as_mut().unwrap().position = position;
        }

        fn release(&mut self, _: HoldableId, force: Vec2) {
            self.released = Some(force);
        }

        fn wall_booster_in(&self, area: Rect, _: Facing) -> bool {
            self.wall_booster
                .is_some_and(|booster| booster.overlaps(area))
        }
    }

    #[test]
    fn ledge_checks_forward_the_probe_to_area_only_worlds() {
        struct Ledge(Rect);

        impl World for Ledge {
            fn bounds(&self) -> Rect {
                Rect::new(0, 0, 320, 184)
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

            fn ledge_blocked(&self, area: Rect) -> bool {
                area == self.0
            }
        }

        let player = Player::new((40, 60), Inventory::default());
        let probe = player.hurtbox().offset(2, 0);
        let world = Ledge(probe);
        let body = player.collider.at(player.place());
        assert!(world.ledge_blocked_for(probe, body, Facing::Left));
        assert!(player.dash_correct_blocked(&world, 2, 0));
        assert!(!player.dash_correct_blocked(&world, -2, 0));
    }

    const FIRST_JUMP_THROUGH: u32 = 100;
    const FLOOR: Rect = Rect::new(-40, 160, 400, 24);
    /// Its left face is at 200, and it stands on the floor.
    const WALL: Rect = Rect::new(200, 0, 16, 160);
    const NONE: Controls = Controls {
        left: 0.0,
        right: 0.0,
        up: 0.0,
        down: 0.0,
        jump: false,
        dash: false,
        crouch_dash: false,
        jump_pressed: false,
        dash_pressed: false,
        crouch_dash_pressed: false,
        grab: false,
    };
    const RIGHT: Controls = Controls { right: 1.0, ..NONE };
    const LEFT: Controls = Controls { left: 1.0, ..NONE };
    const JUMP: Controls = Controls { jump: true, ..NONE };
    const GRAB: Controls = Controls { grab: true, ..NONE };
    const DASH: Controls = Controls { dash: true, ..NONE };

    /// Plays the part of the level loop: input, freezes and then the player.
    struct Game {
        room: Room,
        player: Player,
        input: PlayerInput,
        freeze: f32,
        events: Vec<Event>,
    }

    impl Game {
        fn new(solids: &[Rect], position: (i32, i32)) -> Game {
            Game {
                room: Room {
                    solids: solids.to_vec(),
                    ..Room::default()
                },
                player: Player::new(position, Inventory::default()),
                input: PlayerInput::default(),
                freeze: 0.0,
                events: Vec::new(),
            }
        }

        fn tick(&mut self, controls: Controls) {
            self.input.update(&controls);
            if self.freeze > 0.0 {
                self.freeze = (self.freeze - DELTA).max(0.0);
                return;
            }
            self.player.update(&mut self.room, &mut self.input);
            for event in self.player.take_events() {
                if let Event::Freeze(time) = event {
                    self.freeze = self.freeze.max(time);
                }
                self.events.push(event);
            }
        }

        fn hold(&mut self, ticks: u32, controls: Controls) {
            for _ in 0..ticks {
                self.tick(controls);
            }
        }

        /// Ticks until the player leaves `state`.
        fn ticks_in(&mut self, state: State, controls: Controls) -> u32 {
            let mut ticks = 0;
            while self.player.state() == state {
                self.tick(controls);
                ticks += 1;
            }
            ticks
        }

        fn jumped(&self, jump: Jump) -> bool {
            self.events.contains(&Event::Jumped(jump))
        }
    }

    #[test]
    fn runs_up_to_speed_and_keeps_fractions_of_a_pixel() {
        let mut game = Game::new(&[FLOOR], (100, 160));
        game.hold(6, RIGHT);
        assert_eq!(game.player.speed.x, 90.0);
        game.hold(60, RIGHT);
        // 5 ticks of ramp add 16.67 per second each, and 61 run at 90.
        assert_eq!(game.player.position(), (196, 160));
        assert!((game.player.exact_position().x - 195.67).abs() < 0.01);
        assert_eq!(game.player.position().1, 160);
    }

    #[test]
    fn a_scene_can_take_over_and_hand_back_part_of_a_pixel() {
        // Far into a map, an exact position has no room for all of it.
        let far = (20_000, 160);
        let floor = Rect::new(19_900, 160, 400, 24);
        let mut walked = Game::new(&[floor], far);
        walked.hold(7, RIGHT);
        let (position, remainder) = (walked.player.position(), walked.player.remainder());
        assert_ne!(
            walked.player.exact_position().x - position.0 as f32,
            remainder.x
        );
        let mut arrived = Game::new(&[floor], far);
        arrived.tick(NONE);
        arrived.player.set_position(position);
        arrived.player.set_remainder(remainder);
        arrived.player.speed = walked.player.speed;
        for _ in 0..30 {
            walked.tick(RIGHT);
            arrived.tick(RIGHT);
            assert_eq!(arrived.player.position(), walked.player.position());
            assert_eq!(arrived.player.remainder(), walked.player.remainder());
        }
    }

    #[test]
    fn holding_jump_goes_higher_than_tapping_it() {
        let peak = |held: u32| {
            let mut game = Game::new(&[FLOOR], (100, 160));
            game.tick(NONE);
            (0..60)
                .map(|tick| {
                    game.tick(if tick < held { JUMP } else { NONE });
                    game.player.position().1
                })
                .min()
                .unwrap()
        };
        assert_eq!((peak(1), peak(60)), (153, 133));
    }

    #[test]
    fn a_second_key_presses_a_button_that_is_still_held() {
        // Long enough for the first press to leave the buffer, and to land.
        let mut game = Game::new(&[FLOOR], (100, 160));
        game.tick(NONE);
        game.hold(90, JUMP);
        assert!(game.player.on_ground());
        game.events.clear();
        game.tick(JUMP);
        assert!(!game.jumped(Jump::Normal), "holding on is no press");
        game.tick(Controls { jump_pressed: true, ..JUMP });
        assert!(game.jumped(Jump::Normal));

        for (held, again) in [
            (DASH, Controls { dash_pressed: true, ..DASH }),
            (
                Controls { crouch_dash: true, ..NONE },
                Controls { crouch_dash: true, crouch_dash_pressed: true, ..NONE },
            ),
        ] {
            let mut game = Game::new(&[FLOOR], (100, 160));
            game.tick(NONE);
            game.hold(90, held);
            assert_eq!(game.player.state(), State::Normal);
            game.tick(held);
            assert_eq!(game.player.state(), State::Normal, "holding on is no press");
            game.tick(again);
            assert_eq!(game.player.state(), State::Dash);
        }

        // A scene that has the controls takes the second press, too.
        let mut input = PlayerInput::default();
        input.update(&JUMP);
        input.disable(false);
        input.update(&Controls { jump_pressed: true, ..JUMP });
        assert!(!input.jump_pressed());
    }

    #[test]
    fn a_jump_just_after_leaving_a_ledge_still_counts() {
        let jumps_after = |ticks: u32| {
            let mut game = Game::new(&[Rect::new(0, 160, 100, 24)], (96, 160));
            while game.player.on_ground() || game.player.position().0 < 104 {
                game.tick(RIGHT);
            }
            // The loop spends the first tick in the air.
            game.hold(ticks - 1, RIGHT);
            game.tick(Controls {
                jump: true,
                ..RIGHT
            });
            game.jumped(Jump::Normal)
        };
        assert!(jumps_after(4));
        assert!(!jumps_after(7));
    }

    #[test]
    fn a_jump_pressed_just_before_landing_waits_for_the_ground() {
        let lands_jumping = |early: u32| {
            let mut fall = Game::new(&[FLOOR], (100, 120));
            let mut airtime = 0;
            while !fall.player.on_ground() {
                fall.tick(NONE);
                airtime += 1;
            }
            let mut game = Game::new(&[FLOOR], (100, 120));
            game.hold(airtime - 1 - early, NONE);
            game.hold(early + 1, JUMP);
            game.jumped(Jump::Normal)
        };
        assert!(lands_jumping(4));
        assert!(!lands_jumping(6));
    }

    #[test]
    fn slides_down_and_jumps_off_walls() {
        let mut game = Game::new(&[FLOOR, WALL], (196, 60));
        game.hold(12, RIGHT);
        assert!(game.player.speed.y < 60.0, "{}", game.player.speed.y);
        game.tick(Controls {
            jump: true,
            ..RIGHT
        });
        assert!(game.jumped(Jump::Wall(Facing::Left)));
        assert_eq!(game.player.speed, vec2(-130.0, -105.0));
        // Holding towards the wall does not cut the jump short at first.
        game.hold(
            8,
            Controls {
                jump: true,
                ..RIGHT
            },
        );
        assert!(game.player.speed.x < -80.0);
    }

    #[test]
    fn climbing_costs_stamina_until_the_player_falls() {
        let mut game = Game::new(&[FLOOR, WALL], (196, 120));
        game.tick(GRAB);
        assert_eq!(game.player.state(), State::Climb);
        let mut held = 1;
        while game.player.state() == State::Climb {
            game.tick(GRAB);
            held += 1;
        }
        // 110 at 10 per second, after a free first tenth of a second.
        assert_eq!(held, 667);
        assert!(game.player.is_tired());
        game.hold(5, GRAB);
        assert_eq!(game.player.state(), State::Normal);
    }

    #[test]
    fn climbs_over_the_top_of_a_wall() {
        let mut game = Game::new(&[FLOOR, Rect::new(200, 120, 64, 40)], (196, 150));
        game.hold(90, Controls { up: 1.0, ..GRAB });
        assert!(game.events.contains(&Event::ClimbedLedge));
        assert_eq!(game.player.position().1, 120);
        assert!(game.player.on_ground());
    }

    #[test]
    fn a_climb_jump_away_from_the_wall_is_refunded() {
        let mut game = Game::new(&[FLOOR, WALL], (196, 120));
        game.hold(10, GRAB);
        let before = game.player.stamina;
        game.tick(Controls { jump: true, ..GRAB });
        assert!(game.jumped(Jump::Climb));
        assert!(game.player.stamina < before - 27.0);
        game.hold(2, Controls { jump: true, ..LEFT });
        assert!((game.player.stamina - before).abs() < 0.2);
        // The boost of 130 has already lost one tick of air friction.
        assert!((game.player.speed.x + 125.667).abs() < 0.001);
    }

    #[test]
    fn dashes_in_eight_directions_aimed_during_the_freeze() {
        let mut game = Game::new(&[], (100, 100));
        game.tick(DASH);
        assert_eq!(game.player.state(), State::Dash);
        game.hold(4, Controls { up: 1.0, ..LEFT });
        let diagonal = game.player.dash_direction();
        assert!((diagonal.x + 0.7071).abs() < 0.001 && (diagonal.y + 0.7071).abs() < 0.001);
        assert_eq!(game.player.dashes, 0);
        let mut moving = 0;
        while game.player.state() == State::Dash {
            game.tick(NONE);
            moving += 1;
        }
        assert_eq!(moving, 10);
        // It ends at 160, with the upward part cut by a quarter.
        assert!((game.player.speed.x + 113.1).abs() < 0.1);
        assert!((game.player.speed.y + 84.9).abs() < 0.1);
    }

    #[test]
    fn dash_skid_dust_requires_player_control() {
        let mut player = Player::new((0, 0), Default::default());
        player.on_ground = true;
        player.speed.x = -90.0;
        player.dash_direction = vec2(-1.0, 0.0);
        player.move_x = 1;
        player.dash_attack = 0.1;
        for (state, draws) in [(State::Normal, 9), (State::Dummy, 0)] {
            player.state = state;
            let mut sky = crate::summit::Sky::default();
            sky.begin_tick(0.02, DELTA, false);
            let mut expected = sky.random.clone();
            sky.player_turn(&player, &[]);
            for _ in 0..draws {
                expected.next();
            }
            assert_eq!(sky.random.next(), expected.next());
        }
    }

    #[test]
    fn a_grounded_down_diagonal_dash_jumps_into_a_super_slide() {
        let mut game = Game::new(&[FLOOR], (60, 160));
        game.tick(NONE);
        let aim = Controls { down: 1.0, ..RIGHT };
        game.tick(Controls { dash: true, ..aim });
        game.hold(8, aim);
        assert!(game.player.is_ducking());
        // The sideways part of the diagonal, times 1.2.
        assert!((game.player.speed.x - 203.647).abs() < 0.001 && game.player.speed.y == 0.0);
        game.tick(Controls { jump: true, ..aim });
        assert!(game.jumped(Jump::SuperSlide));
        assert_eq!(game.player.speed.x, 325.0);
    }

    #[test]
    fn a_dash_block_can_bounce_a_dash_back() {
        let mut game = Game::new(&[FLOOR, WALL], (180, 160));
        game.room.dash_result = Some(DashCollision::Rebound);
        game.tick(NONE);
        game.tick(Controls {
            dash: true,
            ..RIGHT
        });
        while game.player.state() == State::Dash {
            game.tick(RIGHT);
        }
        assert_eq!(game.player.speed, vec2(-120.0, -120.0));
    }

    #[test]
    fn a_dash_down_reaches_the_jump_through_platform_it_lands_on() {
        let land = |controls: Controls, result| {
            let mut game = Game::new(&[FLOOR], (100, 100));
            // The player falls past the first.
            game.room.jump_throughs = vec![Rect::new(120, 110, 40, 5), Rect::new(80, 130, 40, 5)];
            game.room.dash_result = Some(result);
            game.tick(controls);
            while game.player.position().1 < 130 {
                game.tick(controls);
            }
            game.tick(controls);
            game
        };
        let down = Controls { down: 1.0, ..DASH };
        let platform = (SolidId(FIRST_JUMP_THROUGH + 1), (0, 1));
        let stopped = land(down, DashCollision::StopRed);
        assert_eq!(stopped.room.dashed, [platform]);
        assert_eq!(stopped.player.speed.y, 0.0);
        let bounced = land(down, DashCollision::Bounce);
        assert_eq!(bounced.room.dashed, [platform]);
        assert!(bounced.player.speed.y < 0.0);
        assert_eq!(land(NONE, DashCollision::Bounce).room.dashed, []);
    }

    #[test]
    fn swims_floats_to_the_surface_and_jumps_out() {
        let mut game = Game::new(&[FLOOR], (100, 116));
        game.room.water.push(Rect::new(0, 100, 320, 60));
        game.player.dashes = 0;
        game.hold(3, NONE);
        assert_eq!(game.player.state(), State::Swim);
        assert_eq!(game.player.dashes, 1);
        game.hold(120, NONE);
        assert_eq!(game.player.position().1, 109);
        assert_eq!(game.player.state(), State::Swim);
        game.tick(JUMP);
        assert_eq!(game.player.state(), State::Normal);
        assert!(game.jumped(Jump::Normal));
    }

    #[test]
    fn who_feels_deep_water_as_a_fall_ends_swims_in_the_next_step() {
        // How the long fall of chapter 6 ends: rising slowly, and not yet swimming.
        let end_fall = |feels: bool, surface: i32| {
            let mut game = Game::new(&[FLOOR], (100, 140));
            let water = Rect::new(0, surface, 320, 160 - surface);
            game.room.water.push(water);
            game.player.speed = vec2(0.0, -20.0);
            if feels {
                game.player.update_swim_state(&mut game.room);
            }
            let state = game.player.state();
            let speed = game.player.speed.y;
            game.tick(NONE);
            (state, speed, game.player.speed.y.round())
        };
        assert_eq!(end_fall(true, 20), (State::Swim, -20.0, -10.0));
        assert_eq!(end_fall(false, 20), (State::Normal, -20.0, -5.0));
        // The feet alone are wet.
        assert_eq!(end_fall(true, 135).0, State::Normal);
    }

    #[test]
    fn jump_through_platforms_stop_only_falls() {
        let mut game = Game::new(&[FLOOR], (100, 160));
        game.room.jump_throughs.push(Rect::new(80, 140, 40, 5));
        game.tick(NONE);
        game.hold(60, JUMP);
        assert_eq!(game.player.position(), (100, 140));
        assert!(game.player.on_ground());
    }

    #[test]
    fn an_explosion_launches_until_the_speed_drops() {
        let mut game = Game::new(&[], (100, 100));
        game.tick(NONE);
        let from = vec2(110.0, 95.0);
        let normal = game
            .player
            .explode_launch(&mut game.room, &game.input, from, true, false);
        assert_eq!(normal, vec2(-1.0, 0.0));
        assert_eq!(game.player.state(), State::Launch);
        assert_eq!(game.player.speed, vec2(-280.0, -150.0));
        let mut ticks = 0;
        while game.player.state() == State::Launch {
            game.tick(NONE);
            ticks += 1;
        }
        assert!(game.player.speed.length() < 220.0);
        assert!((10..60).contains(&ticks), "{ticks}");
    }

    /// The room and the place are made up. The ticks are those of the recorded starts.
    #[test]
    fn temple_fall_steers_then_lands_and_releases_on_the_coroutine_ticks() {
        let mut game = Game::new(&[FLOOR], (100, 100));
        game.player.speed = vec2(20.0, 30.0);
        game.player.start_temple_fall(&mut game.room, 160.0);
        assert_eq!(game.player.state(), State::TempleFall);
        assert!(game.player.in_control());

        game.tick(NONE);
        assert_eq!(game.player.facing, Facing::Right);
        assert_eq!(game.player.speed.x, 20.0 + 325.0 * DELTA);
        assert_eq!(game.player.speed.y, 30.0 + 225.0 * DELTA);
        let expected_x = 100.0 + game.player.speed.x * DELTA;
        let whole = game.player.position().0 as f32;
        let remainder = game.player.remainder().x;
        assert_eq!(whole + remainder, game.player.exact_position().x);
        assert!((game.player.exact_position().x - expected_x).abs() <= 0.5);
        assert!(!game.events.contains(&Event::TempleLanded { dashes: 1 }));

        game.player.set_position((100, 158));
        game.player.set_remainder(Vec2::ZERO);
        game.player.speed = vec2(0.0, 160.0);
        game.tick(NONE);
        // Ground is sampled before movement. This tick collides with the floor,
        // but the coroutine does not observe that collision until the next tick.
        assert!(!game.player.on_ground());
        assert_eq!(game.player.position().1, 160);
        assert!(!game.events.contains(&Event::TempleLanded { dashes: 1 }));
        assert_eq!(game.player.state(), State::TempleFall);

        game.tick(NONE);
        assert!(game.player.on_ground());
        assert_eq!(game.player.position().1, 160);
        assert_eq!(game.player.speed.x, 0.0);
        assert!(game.events.contains(&Event::TempleLanded { dashes: 1 }));
        assert_eq!(game.player.state(), State::TempleFall);

        game.events.clear();
        let mut updates = 0;
        while game.player.state() == State::TempleFall {
            game.tick(NONE);
            updates += 1;
            assert!(updates <= 60, "release did not arrive: {updates}");
        }
        assert_eq!(updates, 60);
        assert_eq!(game.player.routine, None);
    }

    #[test]
    fn temple_fall_keeps_the_exact_fraction_when_steering() {
        let far = (20_000, 100);
        let floor = Rect::new(19_900, 160, 400, 24);
        let mut game = Game::new(&[floor], far);
        game.player.set_remainder(vec2(0.25, -0.125));
        let whole = game.player.position();
        let remainder = game.player.remainder();
        game.player.start_temple_fall(&mut game.room, 20_160.0);
        game.tick(NONE);
        let speed = game.player.speed;
        let moved_x = (remainder.x + speed.x * DELTA).round_ties_even();
        let moved_y = (remainder.y + speed.y * DELTA).round_ties_even();
        let expected = vec2(
            whole.0 as f32 + moved_x + remainder.x + speed.x * DELTA - moved_x,
            whole.1 as f32 + moved_y + remainder.y + speed.y * DELTA - moved_y,
        );
        let actual = game.player.exact_position();
        assert_eq!(actual.x.to_bits(), expected.x.to_bits());
        assert_eq!(actual.y.to_bits(), expected.y.to_bits());
        assert!(game.player.in_control());
    }

    #[test]
    fn jumps_in_from_below_the_room() {
        let mut game = Game::new(&[FLOOR], (0, 0));
        game.player = Player::jumping_in((40, 160), Inventory::default());
        let below = game.room.bounds().bottom() + 16;
        let (mut highest, mut hangs) = (below, 0);
        for tick in 1..82 {
            game.tick(LEFT);
            let player = &game.player;
            assert_eq!(player.state(), State::SummitLand, "tick {tick}");
            assert_eq!(player.position().0, 40, "tick {tick}");
            assert_eq!(player.facing, Facing::Right, "tick {tick}");
            assert!(!player.in_control() && player.is_jumping_in());
            if tick <= 31 {
                assert_eq!(player.position().1, below, "tick {tick}");
            }
            highest = highest.min(player.position().1);
            hangs += i32::from(tick > 61 && tick < 80 && player.speed == Vec2::ZERO);
        }
        assert!(highest < 160 - 8, "they fly on above their place");
        assert_eq!(hangs, 7, "they hang at the top");
        game.tick(NONE);
        assert_eq!(game.player.state(), State::Normal);
        assert_eq!(game.player.position(), (40, 160));
    }

    #[test]
    fn wakes_up_where_a_chapter_begins() {
        let mut game = Game::new(&[FLOOR], (0, 0));
        game.player = Player::waking_up((40, 160), Inventory::default());
        // No key counts.
        let keys = Controls {
            jump: true,
            dash: true,
            ..LEFT
        };
        // The ticks are those of the recorded start of the Temple's B-side.
        for tick in 1..190 {
            game.tick(keys);
            let player = &game.player;
            assert_eq!(player.state(), State::WakeUp, "tick {tick}");
            assert_eq!(player.is_asleep(), tick < 32, "tick {tick}");
            assert_eq!((player.position(), player.speed), ((40, 160), Vec2::ZERO));
            assert_eq!(player.facing, Facing::Right, "tick {tick}");
            assert!(player.on_ground() && !player.in_control(), "tick {tick}");
        }
        game.tick(NONE);
        assert_eq!(game.player.state(), State::Normal);
        assert_eq!(game.player.position(), (40, 160));
    }

    #[test]
    fn walks_in_from_outside_the_room() {
        // The ways, times and parts of a pixel are those of recorded chapters.
        for (spawn, facing, from, free, part) in [
            (8, Facing::Right, -16, 54, 0.4),
            (16, Facing::Right, -16, 61, -0.1333),
            (24, Facing::Right, -16, 69, 0.4),
            (32, Facing::Right, -16, 76, -0.1333),
            (48, Facing::Right, -16, 91, -0.1333),
            (296, Facing::Left, 336, 69, -0.4),
        ] {
            let mut game = Game::new(&[FLOOR], (0, 0));
            game.player = Player::walking_in((spawn, 160), facing, Inventory::default());
            assert_eq!(game.player.position(), (spawn, 160), "while the room loads");
            // The other way, a jump and a dash: no key counts.
            let keys = Controls {
                jump: true,
                dash: true,
                ..if facing == Facing::Right { LEFT } else { RIGHT }
            };
            let step = 64.0 * DELTA * facing.sign() as f32;
            for tick in 1..free {
                game.tick(keys);
                let player = &game.player;
                assert_eq!(player.state(), State::WalkIn, "{spawn}, tick {tick}");
                assert_eq!((player.facing, player.speed), (facing, Vec2::ZERO));
                let x = player.exact_position().x;
                match tick {
                    1..20 => assert_eq!(x, from as f32, "{spawn}, tick {tick}"),
                    20 => assert!((x - from as f32 - step).abs() < 0.001, "{spawn}: {x}"),
                    _ => {}
                }
                assert_eq!(player.exact_position().y, 160.0);
            }
            game.tick(keys);
            assert_eq!(game.player.state(), State::Normal, "{spawn}");
            assert_eq!(game.player.position(), (spawn, 160));
            let left = game.player.exact_position().x - spawn as f32;
            assert!((left - part).abs() < 0.001, "{spawn} keeps {left}");
            game.hold(5, NONE);
            assert_eq!(game.player.state(), State::Normal);
        }
    }

    #[test]
    fn a_wall_ends_the_walk_in() {
        let wall = Rect::new(0, 100, 4, 60);
        let mut game = Game::new(&[FLOOR, wall], (0, 0));
        game.player = Player::walking_in((40, 160), Facing::Right, Inventory::default());
        let mut before = 0;
        while game.player.position().0 != 40 || before == 0 {
            before = game.player.position().0;
            game.tick(NONE);
            assert_eq!(game.player.state(), State::WalkIn);
        }
        assert_eq!(before, -4, "stopped with the wall right ahead");
        assert!(!game.player.is_walking_in());
    }

    #[test]
    fn death_render_progress_shares_the_simulation_curve() {
        let mut game = Game::new(&[FLOOR], (100, 160));
        game.tick(NONE);
        assert!(game.player.die(vec2(-1.0, 0.0)));
        // Hit and the freeze before the tween starts have no visual progress.
        assert_eq!(game.player.death().unwrap().render_state().1, 0.0);
        game.tick(NONE);
        assert_eq!(game.player.death().unwrap().render_state().1, 0.0);
        // The harness's freeze returns before Death::update. Advance through
        // the actual Hit -> StartKnockback -> Knockback steps, not a tick guess.
        while !matches!(
            game.player.death().unwrap().step,
            DeathStep::Knockback { .. }
        ) {
            game.tick(NONE);
        }
        let death = game.player.death().unwrap();
        let DeathStep::Knockback { tween, .. } = death.step else {
            panic!("knockback did not start")
        };
        let (_, progress) = death.render_state();
        assert_eq!(progress, Death::ease_knockback(tween));
        let left = tween.max(0.0) / DEATH_KNOCKBACK_TIME;
        let expected = 1.0 - f64::from(left * left * left) as f32;
        assert_eq!(progress, expected);
        let expected_x = 100.0 - 24.0 * progress;
        assert!((death.position.x - expected_x).abs() < 0.0001);
    }

    #[test]
    fn dies_bursts_and_respawns() {
        let mut game = Game::new(&[FLOOR], (100, 160));
        game.tick(NONE);
        assert!(game.player.die(vec2(-1.0, 0.0)));
        assert!(!game.player.die(vec2(-1.0, 0.0)));
        let (direction, progress) = game.player.death().unwrap().render_state();
        assert_eq!(direction, vec2(-1.0, 0.0));
        assert_eq!(progress, 0.0);
        while !game.player.death().unwrap().finished {
            game.tick(NONE);
        }
        assert!(game.events.contains(&Event::Burst));
        // Knocked back almost 24 pixels, then up 5.
        let body = game.player.death().unwrap().position;
        assert!((body.x - 76.4).abs() < 0.1 && body.y == 155.0, "{body:?}");

        game.player = Player::respawning((40, 160), Inventory::default());
        game.hold(35, RIGHT);
        assert_eq!(
            (game.player.state(), game.player.position()),
            (State::Respawn, (40, 160))
        );
        game.hold(5, RIGHT);
        assert_eq!(game.player.state(), State::Normal);
        assert!(game.player.position().0 > 40);
    }

    #[test]
    fn moving_solids_carry_lift_and_crush() {
        let platform = Rect::new(80, 160, 40, 8);
        let mut game = Game::new(&[], (100, 160));
        let lift = vec2(0.0, -200.0);
        game.player
            .solid_moved(&mut game.room, &game.input, platform, (0, -3), lift);
        assert_eq!(game.player.position(), (100, 157));
        game.room.solids.push(platform.offset(0, -3));
        game.tick(JUMP);
        // The lift that a jump inherits stops at 130.
        assert_eq!(game.player.speed.y, -235.0);

        // A ceiling lowered onto a standing player ducks them, then kills them.
        let mut game = Game::new(&[FLOOR], (100, 160));
        let ceiling = Rect::new(80, 100, 40, 48);
        game.player
            .solid_moved(&mut game.room, &game.input, ceiling, (0, 4), Vec2::ZERO);
        assert!(game.player.is_ducking());
        assert_eq!(game.player.state(), State::Normal);
        game.player.held = Some((HoldableId(0), true));
        let ceiling = Rect::new(-40, 104, 400, 48);
        game.player
            .solid_moved(&mut game.room, &game.input, ceiling, (0, 7), Vec2::ZERO);
        assert_eq!(game.player.state(), State::Dead);
        // What they held falls at once, not on their next update.
        assert_eq!(game.player.holding(), None);
        assert_eq!(game.room.released, Some(Vec2::ZERO));
    }

    const DREAM_BLOCK: Rect = Rect::new(120, 100, 40, 40);
    const DASH_RIGHT: Controls = Controls {
        dash: true,
        ..RIGHT
    };

    #[test]
    fn a_dream_dash_crosses_the_block_and_refills_the_dash() {
        let mut game = Game::new(&[FLOOR, DREAM_BLOCK], (110, 120));
        game.room.dream_block = Some(SolidId(1));
        game.tick(NONE);
        game.hold(6, DASH_RIGHT);
        assert_eq!(game.player.state(), State::DreamDash);
        assert_eq!(
            (game.player.position(), game.player.dashes),
            ((116, 120), 0)
        );
        assert_eq!(game.ticks_in(State::DreamDash, DASH_RIGHT), 12);
        assert_eq!(
            (game.player.position(), game.player.dashes),
            ((168, 120), 1)
        );
        assert!(game.room.left_dream_block && game.player.has_dream_jump());
    }

    #[test]
    fn a_dream_dash_into_a_wall_kills() {
        let behind = Rect::new(160, 100, 40, 40);
        let mut game = Game::new(&[FLOOR, DREAM_BLOCK, behind], (110, 120));
        game.room.dream_block = Some(SolidId(1));
        game.tick(NONE);
        game.hold(18, DASH_RIGHT);
        assert_eq!(game.player.state(), State::Dead);
    }

    #[test]
    fn boosters_hold_the_player_and_red_ones_dash_until_a_wall() {
        let boosted = |red: bool| {
            let mut game = Game::new(&[FLOOR, WALL], (100, 120));
            game.tick(NONE);
            let center = vec2(100.0, 112.0);
            game.player.boost(&mut game.room, BoosterId(7), center, red);
            assert_eq!(game.ticks_in(State::Boost, RIGHT), 17);
            assert_eq!(game.player.position(), (100, 117));
            game
        };
        let mut green = boosted(false);
        assert_eq!(green.ticks_in(State::Dash, RIGHT), 15);
        assert_eq!(green.room.dashed_from, Some(BoosterId(7)));
        assert_eq!(green.player.position(), (143, 117));

        let mut red = boosted(true);
        assert_eq!(red.ticks_in(State::RedDash, RIGHT), 29);
        assert_eq!(red.player.position(), (196, 117));
        assert_eq!(red.ticks_in(State::Squash, RIGHT), 7);
        assert_eq!(red.player.state(), State::Normal);
    }

    #[test]
    fn a_feather_flies_for_two_seconds_after_an_opening_low_gravity_slows() {
        let flight = |space: bool| {
            let mut game = Game::new(&[], (100, 120));
            game.room.space = space;
            game.tick(NONE);
            game.player.start_flight(&mut game.room);
            let ticks = game.ticks_in(State::Fly, RIGHT);
            assert_eq!(game.player.position(), (464, 120));
            assert_eq!(game.player.speed, vec2(140.0, 0.0));
            ticks
        };
        assert_eq!((flight(false), flight(true)), (147, 166));
    }

    /// The original crashes here. See [`Player::end_fly`].
    #[test]
    fn a_flight_begun_under_a_low_ceiling_ends_in_a_duck() {
        let ceiling = Rect::new(0, 140, 320, 13);
        let mut game = Game::new(&[FLOOR, ceiling], (100, 160));
        game.player.set_ducking(true);
        game.player.start_flight(&mut game.room);
        game.player.throw(&mut game.room, Vec2::ZERO);
        assert!(game.player.is_ducking());
        assert_eq!(game.player.position(), (100, 160));
    }

    #[test]
    fn a_breaking_block_throws_the_player_who_can_still_jump() {
        let mut game = Game::new(&[], (100, 120));
        game.tick(NONE);
        game.player.throw(&mut game.room, vec2(90.0, -200.0));
        game.tick(JUMP);
        assert!(game.jumped(Jump::Normal));
    }

    #[test]
    fn pickup_hiccup_swim_and_summit_callbacks_emit_their_own_cues() {
        let mut room = Room::default();
        let input = PlayerInput::default();
        let mut player = Player::new((32, 32), Inventory::default());
        player.held = Some((HoldableId(1), false));
        player.speed = vec2(181.0, 0.0);
        player.advance_routine(&mut room, &input, Routine::PickupStarted);
        assert_eq!(
            player.take_cues(),
            [
                Cue::Player("event:/char/madeline/crystaltheo_lift"),
                Cue::AtFeet("event:/new_content/game/10_farewell/glider_platform_dissipate"),
            ]
        );
        player.held = Some((HoldableId(1), true));
        player.advance_routine(&mut room, &input, Routine::PickupStarted);
        assert_eq!(
            player.take_cues(),
            [Cue::Player("event:/char/madeline/crystaltheo_lift")]
        );
        player.set_ducking(true);
        player.hiccup(&mut room);
        assert_eq!(
            player.take_cues(),
            [Cue::Player(
                "event:/new_content/char/madeline/hiccup_ducking"
            )]
        );
        player.set_ducking(false);
        player.hiccup(&mut room);
        assert_eq!(
            player.take_cues(),
            [Cue::Player(
                "event:/new_content/char/madeline/hiccup_standing"
            )]
        );
        room.water.push(Rect::new(0, 0, 64, 64));
        player.begin_dash(&room);
        player.announce_dash(&mut room);
        player.announce_dash(&mut room);
        assert_eq!(
            player.take_cues(),
            [Cue::Player("event:/char/madeline/water_dash_gen")]
        );
        player.advance_routine(&mut room, &input, Routine::SummitHanging(0.0));
        assert_eq!(
            player.take_cues(),
            [Cue::Player("event:/char/madeline/summit_areastart")]
        );
    }

    fn game_with_holdable(solids: &[Rect], heavy: bool) -> Game {
        let mut game = Game::new(solids, (100, 160));
        game.room.holdable = Some(Holdable {
            id: HoldableId(3),
            position: vec2(104.0, 160.0),
            heavy,
        });
        game.tick(NONE);
        game.tick(GRAB);
        assert_eq!(game.player.state(), State::Pickup);
        assert_eq!(game.ticks_in(State::Pickup, GRAB), 12);
        assert_eq!(game.player.holding(), Some(HoldableId(3)));
        game
    }

    #[test]
    fn a_heavy_object_slows_the_run_until_it_is_thrown_or_dropped() {
        let carry = || {
            let mut game = game_with_holdable(&[FLOOR], true);
            let above = game.room.holdable.unwrap().position;
            assert_eq!(above, vec2(100.0, 148.0));
            game.hold(
                30,
                Controls {
                    grab: true,
                    ..RIGHT
                },
            );
            assert_eq!(game.player.speed.x, 70.0);
            assert_eq!(game.player.position(), (133, 160));
            game
        };
        let mut thrown = carry();
        thrown.tick(RIGHT);
        assert_eq!(thrown.room.released, Some(vec2(1.0, 0.0)));
        assert!((thrown.player.speed.x - 6.67).abs() < 0.01);

        let mut dropped = carry();
        dropped.tick(Controls { down: 1.0, ..NONE });
        assert_eq!(dropped.room.released, Some(Vec2::ZERO));
        assert_eq!(dropped.player.holding(), None);
    }

    #[test]
    fn only_a_horizontal_throw_signals_once_per_held_object() {
        for heavy in [true, false] {
            for (force, throws) in [
                (Vec2::ZERO, 0),
                (vec2(-0.8, -0.25), 0),
                (vec2(1.0, 0.0), 1),
                (vec2(-1.0, 0.0), 1),
            ] {
                let mut game = game_with_holdable(&[FLOOR], heavy);
                game.player.release_held(&mut game.room, force);
                game.player.release_held(&mut game.room, force);
                let events = game.player.take_events();
                assert_eq!(events.iter().filter(|e| **e == Event::ThrewHeld).count(), throws);
                assert_eq!(game.room.released, Some(force));
            }
        }
    }

    #[test]
    fn a_glider_slows_the_fall_and_steers_with_the_stick() {
        let falls = |up: f32, down: f32| {
            let mut game = game_with_holdable(&[], false);
            game.hold(
                120,
                Controls {
                    grab: true,
                    up,
                    down,
                    ..NONE
                },
            );
            game.player.speed.y
        };
        // Half a push is too little for a fast fall, but steers a glider.
        assert_eq!(
            (falls(0.0, 0.0), falls(0.5, 0.0), falls(0.0, 0.5)),
            (40.0, 24.0, 120.0)
        );
    }

    #[test]
    fn a_wall_booster_carries_the_player_up_and_over() {
        let mut game = Game::new(&[FLOOR, Rect::new(200, 60, 16, 100)], (196, 160));
        game.room.wall_booster = Some(Rect::new(198, 60, 2, 100));
        game.tick(NONE);
        game.hold(31, GRAB);
        assert_eq!(game.player.speed.y, -160.0);
        assert_eq!(game.player.position(), (196, 113));
        assert_eq!(game.ticks_in(State::Climb, GRAB), 21);
        // It keeps its speed and adds the lift instead of hopping.
        assert_eq!(game.player.speed.y, -240.0);
    }

    #[test]
    fn wall_boosting_ends_with_the_belt_the_grip_or_the_heat() {
        let belt = Some(Rect::new(198, 0, 2, 160));
        let mut game = Game::new(&[FLOOR, WALL], (196, 160));
        game.room.wall_booster = belt;
        game.tick(NONE);
        let carried_after = |game: &mut Game| {
            let mut ticks = 0;
            while !game.player.is_wall_boosting() {
                game.tick(GRAB);
                ticks += 1;
                assert!(ticks < 30, "the belt never took hold");
            }
            ticks
        };
        // It takes hold only once the pause after the grab is over.
        assert!(carried_after(&mut game) > 2);

        // Ice: the belt is gone from the world, but the player holds on.
        game.room.wall_booster = None;
        game.tick(GRAB);
        assert_eq!(game.player.state(), State::Climb);
        assert!(!game.player.is_wall_boosting());

        // Heat again, with the grip unbroken.
        game.room.wall_booster = belt;
        assert_eq!(carried_after(&mut game), 1);

        game.tick(NONE);
        assert_eq!(game.player.state(), State::Normal);
        assert!(!game.player.is_wall_boosting());

        // The tick of a new grab still tells of the old one.
        while game.player.state() != State::Climb {
            game.tick(GRAB);
        }
        assert!(game.player.is_wall_boosting());
        game.tick(GRAB);
        assert!(!game.player.is_wall_boosting());

        // A jump off the belt ends it at once.
        carried_after(&mut game);
        game.tick(Controls { jump: true, ..GRAB });
        assert!(!game.player.is_wall_boosting());
    }

    #[test]
    fn a_bird_catches_carries_and_throws_the_player() {
        let mut game = Game::new(&[], (100, 100));
        let player = &mut game.player;
        (player.dashes, player.stamina) = (0, 5.0);
        assert!(player.start_bird_fling(&mut game.room, vec2(120.0, 60.5)));
        // No second bird can take them.
        assert!(!player.start_bird_fling(&mut game.room, vec2(0.0, 0.0)));
        assert_eq!((player.dashes, player.stamina), (1, MAX_STAMINA));

        // They go to the claws at 250 pixels a second each way, and hang with
        // their head 8 pixels below the bird's place. Controls do nothing.
        game.tick(Controls { dash: true, ..JUMP });
        let first = game.player.exact_position();
        assert!((first.x - 104.1667).abs() < 0.001 && (first.y - 95.8333).abs() < 0.001);
        game.hold(5, LEFT);
        assert_eq!(game.player.exact_position(), vec2(120.0, 79.5));
        // A hiccup does not shake them loose.
        game.player.hiccup(&mut game.room);
        game.player.follow_bird(vec2(121.0, 60.5));
        game.tick(NONE);
        assert_eq!(game.player.exact_position(), vec2(121.0, 79.5));
        assert_eq!(game.player.state(), State::BirdFling);

        // The throw rises as if jump were held, and left is ignored at first.
        let throw = vec2(380.0, -100.0);
        game.player.finish_bird_fling(&mut game.room, throw);
        assert_eq!(game.player.state(), State::Normal);
        game.hold(11, LEFT);
        assert_eq!(game.player.speed.y, throw.y);
        let forced = game.player.speed.x;
        game.hold(5, LEFT);
        assert!(game.player.speed.y > throw.y);
        // Turning against the throw slows them faster than drifting along it.
        assert!(forced - game.player.speed.x > 5.0 * RUN_REDUCE * DELTA);
    }

    #[test]
    fn a_bird_takes_a_ducking_player_who_drops_what_they_hold() {
        let mut game = game_with_holdable(&[FLOOR], false);
        game.hold(30, GRAB);
        assert!(game.player.holding().is_some());
        game.player.start_bird_fling(&mut game.room, Vec2::ZERO);
        assert_eq!(game.player.holding(), None);
        assert_eq!(game.room.released, Some(Vec2::ZERO));

        // The original hangs them by the hitbox they have, which stays low.
        let mut game = Game::new(&[], (100, 100));
        game.player.set_ducking(true);
        game.player
            .start_bird_fling(&mut game.room, vec2(100.0, 90.0));
        game.hold(5, NONE);
        assert!(game.player.is_ducking());
        assert_eq!(game.player.position(), (100, 104));
    }

    #[test]
    fn a_bird_pulls_nobody_through_a_wall_or_back_from_death() {
        let mut game = Game::new(&[WALL], (180, 100));
        let bird = vec2(240.0, 81.0);
        game.player.start_bird_fling(&mut game.room, bird);
        game.hold(30, NONE);
        assert_eq!(game.player.position(), (196, 100));

        game.player.die(vec2(1.0, 0.0));
        game.player
            .finish_bird_fling(&mut game.room, vec2(380.0, -100.0));
        assert!(!game.player.start_bird_fling(&mut game.room, bird));
        assert_eq!(game.player.state(), State::Dead);
        assert_ne!(game.player.speed, vec2(380.0, -100.0));
    }

    #[test]
    fn a_summit_launch_passes_through_the_next_floor_and_lands_on_it() {
        // Leaving the room below brings the player in from under the floor.
        let mut game = Game::new(&[FLOOR], (100, 210));
        game.tick(NONE);
        game.player.summit_launch(&mut game.room, 104.0);
        game.tick(NONE);
        assert_eq!(game.player.speed.y, -240.0);
        game.player.before_up_transition(&mut game.room);
        assert!(!game.player.in_control());
        assert_eq!(game.ticks_in(State::SummitLand, RIGHT), 87);
        assert_eq!(game.player.position(), (96, 160));
    }

    #[test]
    fn only_a_forced_death_kills_the_invincible() {
        let mut game = Game::new(&[FLOOR], (100, 160));
        game.player.set_assists(Assists {
            invincible: true,
            ..Assists::default()
        });
        assert!(!game.player.die(Vec2::ZERO));
        assert_eq!(game.player.state(), State::Normal);
        assert!(game.player.kill(Vec2::ZERO));
        assert_eq!(game.player.state(), State::Dead);
    }

    /// `Player.Die` locks the state, and `Player.IsRiding` goes by it.
    #[test]
    fn the_dead_rode_what_they_held_or_stood_on() {
        let (below, right) = (Rect::new(90, 160, 20, 8), Rect::new(104, 140, 8, 20));
        for (state, on_floor, on_wall) in [(State::Normal, true, false), (State::Climb, false, true)] {
            let mut game = Game::new(&[], (100, 160));
            game.player.facing = Facing::Right;
            game.player.state = state;
            assert_eq!(game.player.is_riding_solid(below), on_floor);
            assert_eq!(game.player.is_riding_solid(right), on_wall);
            assert!(!game.player.was_riding_solid(below) && !game.player.was_riding_solid(right), "alive");

            assert!(game.player.kill(Vec2::ZERO));
            assert_eq!(game.player.was_riding_solid(below), on_floor, "{state:?}");
            assert_eq!(game.player.was_riding_solid(right), on_wall, "{state:?}");
        }
    }

    #[test]
    fn infinite_dashes_come_back_in_mid_air() {
        let assists = Assists {
            dash_mode: DashMode::Infinite,
            ..Assists::default()
        };
        let mut game = Game::new(&[], (100, 100));
        game.player = Player::new((100, 100), Inventory::default()).with_assists(assists);
        assert_eq!(game.player.dashes, 2);
        game.hold(8, DASH_RIGHT);
        assert_eq!(game.player.dashes, 1);
        game.hold(10, RIGHT);
        assert_eq!(game.player.dashes, 2);
    }

    #[test]
    fn dash_assist_waits_for_a_direction_and_the_button_to_come_up() {
        let mut game = Game::new(&[], (100, 100));
        game.player.set_assists(Assists {
            dash_assist: true,
            ..Assists::default()
        });
        game.tick(NONE);
        game.tick(DASH);
        for _ in 0..100 {
            game.input.update(&Controls {
                dash: true,
                up: 1.0,
                ..NONE
            });
            assert!(game.player.choosing_dash(&game.input));
        }
        assert_eq!(game.player.dash_choice(), Some(vec2(0.0, -1.0)));
        game.input.update(&NONE);
        assert!(!game.player.choosing_dash(&game.input));
        // The choice stays once the stick is let go.
        game.hold(6, NONE);
        assert_eq!(game.player.speed, vec2(0.0, -240.0));
    }

    #[test]
    fn wind_pushes_by_pixels_and_keeps_the_rest() {
        let mut game = Game::new(&[FLOOR], (100, 160));
        for _ in 0..10 {
            let push = vec2(400.0, 0.0) * 0.1 * DELTA;
            game.player.wind_move(&mut game.room, push);
            game.tick(NONE);
        }
        assert_eq!(game.player.position(), (107, 160));
        assert_eq!(game.player.speed, Vec2::ZERO);
    }

    #[test]
    fn public_ground_query_uses_the_current_collider_not_the_cached_flag() {
        let mut game = Game::new(&[FLOOR], (100, 160));
        assert!(!game.player.on_ground());
        assert!(game.player.touches_ground(&game.room));

        game.tick(NONE);
        assert!(game.player.on_ground());
        assert!(game.player.touches_ground(&game.room));

        game.player.set_position((100, 120));
        // A warp does not rewrite the early-physics flag, but the public query
        // immediately sees the new position, as Actor.OnGround does.
        assert!(game.player.on_ground());
        assert!(!game.player.touches_ground(&game.room));
    }

    #[test]
    fn the_birds_dash_climbs_a_ledge_when_it_falls_short() {
        let ledge = Rect::new(200, 80, 120, 104);
        let mut game = Game::new(&[ledge], (170, 116));
        game.player.set_step(0.0);
        game.player.start_bird_dash_tutorial(&mut game.room);
        game.player.set_step(DELTA);
        let mut poses = Vec::new();
        for _ in 0..180 {
            game.tick(LEFT);
            let pose = game.player.scripted_animation().unwrap();
            if poses.last() != Some(&pose) {
                poses.push(pose);
            }
            if pose == "tired" {
                break;
            }
        }
        assert_eq!(poses, ["dash", "fallFast", "wallslide", "climbUp", "jumpFast", "walk", "tired"]);
        assert!(game.events.contains(&Event::ClimbedLedge));
        assert_eq!(game.player.state(), State::BirdDashTutorial);
        assert_eq!(game.player.facing, Facing::Right);
        assert_eq!(game.player.position().1, ledge.y);
        // After landing on the ledge, the player walks by a fractional X distance.
        assert_eq!(game.player.position().0, ledge.x + 16);
        assert!(game.player.place().x > (ledge.x + 16) as f32);
        assert_eq!(game.player.speed, Vec2::ZERO);
    }

    #[test]
    fn temple_void_sleep_only_suspends_gravity_until_the_next_dummy_entry() {
        let mut game = Game::new(&[FLOOR], (100, 140));
        game.player.speed.x = 64.0;
        game.player.start_temple_void_sleep(&mut game.room);
        game.tick(LEFT);
        assert_eq!(game.player.speed, vec2(64.0 - RUN_ACCEL * DELTA, 0.0));
        assert_eq!(game.player.facing, Facing::Right);

        game.player.stop_dummy(&mut game.room);
        game.player.start_dummy(&mut game.room);
        game.tick(NONE);
        assert_eq!(game.player.speed.y, GRAVITY * DELTA);
    }

    #[test]
    fn attraction_uses_the_exact_position_then_snaps_and_clears_the_remainder() {
        let mut game = Game::new(&[], (10, 20));
        game.player.set_remainder(vec2(0.25, -0.5));
        game.player.speed = vec2(90.0, -80.0);
        game.player.start_attract(&mut game.room, vec2(18.5, 23.5));
        assert_eq!(game.player.state(), State::Attract);
        assert_eq!(game.player.speed, Vec2::ZERO);
        assert!(!game.player.at_attract_target());
        let target = vec2(18.0, 24.0);
        let next = approach_point(vec2(10.25, 19.5), target, 200.0 * DELTA);
        game.tick(RIGHT);
        assert_eq!(game.player.exact_position(), next);
        assert_eq!(game.player.speed, Vec2::ZERO);

        game.player.set_position((16, 24));
        game.player.set_remainder(vec2(0.5, 0.0));
        game.player.set_step(0.001);
        game.tick(RIGHT);
        assert!(game.player.at_attract_target());
        assert_eq!(game.player.position(), (18, 24));
        assert_eq!(game.player.remainder(), Vec2::ZERO);
        game.player.boss_push_launch(&mut game.room, Facing::Left);
        assert_eq!(game.player.state(), State::Launch);
        assert!(!game.player.at_attract_target());
    }

    #[test]
    fn a_dummy_walk_keeps_the_players_gravity_and_movement_remainder() {
        let mut game = Game::new(&[FLOOR], (100, 140));
        game.player.start_dummy(&mut game.room);
        game.player.walk_dummy(Facing::Left, 64.0);
        let speed = game.player.speed.x;
        assert_eq!(speed, -RUN_ACCEL * DELTA);
        game.tick(RIGHT);
        assert_eq!(game.player.state(), State::Dummy);
        assert_eq!(game.player.facing, Facing::Left);
        assert_eq!(game.player.speed.x, speed);
        assert!(game.player.speed.y > 0.0);
        let remainder = game.player.remainder();
        assert_ne!(remainder.x, 0.0);
        game.player.end_dummy_walk(Facing::Left, Some(99));
        assert_eq!(game.player.position().0, 99);
        assert_eq!(game.player.speed.x, 0.0);
        assert_eq!(game.player.remainder(), remainder);

        game.player.speed.x = 64.0;
        game.tick(RIGHT);
        assert_eq!(game.player.speed.x, 64.0 - RUN_ACCEL * DELTA);
        game.player.stop_dummy(&mut game.room);
        assert_eq!(game.player.state(), State::Normal);
    }

    #[test]
    fn a_scene_lets_the_player_fall_and_a_cassette_carries_them_back() {
        let mut game = Game::new(&[FLOOR], (100, 160));
        let rising = Controls {
            jump: true,
            ..RIGHT
        };
        game.tick(NONE);
        game.hold(20, RIGHT);
        game.hold(4, rising);
        game.player.start_dummy(&mut game.room);
        assert!(!game.player.in_control());
        game.hold(8, rising);
        game.hold(3, LEFT);
        assert_eq!(game.player.position(), (138, 135));
        game.hold(58, LEFT);
        assert_eq!(game.player.position(), (138, 160));
        assert_eq!(game.player.facing, Facing::Right);

        let remainder = game.player.remainder();
        assert_ne!(remainder.x, 0.0);
        let (target, control) = (vec2(58.0, 120.0), vec2(108.0, 70.0));
        game.player
            .start_cassette_flight(&mut game.room, target, control);
        game.hold(38, LEFT);
        assert_eq!(game.player.facing, Facing::Left);
        assert_eq!(
            game.player.place(),
            vec2(f32::from_bits(0x42f0_eac8), f32::from_bits(0x42f3_8e82))
        );
        assert!(game.player.cassette_flight().unwrap().follows);
        assert_eq!(game.ticks_in(State::CassetteFlight, LEFT), 39);
        assert_eq!(game.player.place(), target);
        assert_eq!(game.player.remainder(), remainder);
        assert!(game.player.cassette_flight().is_none());
    }

    #[test]
    fn slow_motion_shortens_every_tick() {
        let mut game = Game::new(&[FLOOR], (100, 160));
        game.tick(NONE);
        game.player.set_step(DELTA * 0.5);
        game.input.set_step(DELTA * 0.5);
        game.hold(30, RIGHT);
        assert_eq!(game.player.position(), (119, 160));
        game.tick(Controls {
            jump: true,
            ..RIGHT
        });
        game.hold(28, JUMP);
        assert_eq!(game.player.position(), (132, 136));
        // Deep slow motion leaves no pause at the start of a dash.
        game.player.set_step(DELTA * 0.25);
        game.tick(DASH);
        assert_eq!((game.player.state(), game.freeze), (State::Dash, 0.0));
    }

    #[test]
    fn a_scene_dashes_for_the_player_whatever_they_hold() {
        let held = Controls {
            right: 1.0,
            down: 1.0,
            ..NONE
        };
        let pressing = Controls { dash: true, ..held };
        let mut game = Game::new(&[FLOOR], (100, 100));
        game.tick(NONE);
        game.tick(held);
        game.input.disable(false);
        game.tick(held);
        let up = vec2(0.0, -1.0);
        game.player
            .start_scripted_dash(&mut game.room, &mut game.input, up);
        for event in game.player.take_events() {
            if let Event::Freeze(time) = event {
                game.freeze = time;
            }
        }
        // Down was held as the controls went, so the dash is a ducked one.
        assert!(game.player.is_ducking());
        game.tick(held);
        game.input.set_moves(0, -1);
        game.hold(14, pressing);
        assert_eq!(game.player.dash_direction(), up);
        assert_eq!(game.player.position(), (101, 59));
        game.hold(16, pressing);
        game.input.enable();
        // A button held throughout is not a new press.
        game.player.refill_dash();
        game.hold(2, pressing);
        assert_eq!(
            (game.player.state(), game.player.dashes),
            (State::Normal, 1)
        );
        assert!(game.player.speed.x > 0.0);
    }
}
