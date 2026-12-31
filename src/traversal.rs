//! Room objects that change how the player moves: dream blocks, boosters,
//! feathers with or without a bubble, clouds, dash blocks and bounce blocks.
//! Ropes are here too, but only to be drawn: in Celeste nothing touches them.
//!
//! The states these start, such as [`State::DreamDash`], live in
//! [`crate::player`]. [`Traversal`] owns one room's objects. Its platforms live
//! in the shared [`solids::World`], so call [`Traversal::load`] before
//! `Entities::load`, which fixes spikes and springs to them. Each tick, unless
//! the game is frozen:
//!
//! 1. set [`Traversal::others`], then call [`Traversal::before_player`];
//! 2. call [`Player::update`] with a [`World`] that passes the hooks named
//!    under "Answers for the player's `World`" on to the [`Traversal`];
//! 3. call [`Traversal::touch`];
//! 4. enforce the room's edges, but not on a player in [`State::DreamDash`];
//! 5. call [`Traversal::update`].
//!
//! These change the player directly, because the original's objects do so in
//! the middle of their own updates. What is left for the caller comes back as
//! [`Effect`]s.
//!
//! In chapter 2 a scene at the broken mirror teaches the player to dash through
//! dream blocks. It calls [`Traversal::wake_dream_block`], goes on once
//! [`Traversal::is_waking`] is false, and ends with
//! [`Traversal::learn_dream_dash`]. If skipped, it goes straight to the last.

use crate::motion::Tour;
use crate::entities::{SWAY_FREQUENCY, SWAY_HEIGHT};
use crate::maps::{self, Room};
use crate::player::{
    BoosterId, DELTA, DashCollision, Facing, Player, PlayerInput, Rect, Solid, SolidId, State,
    Vec2, World, vec2,
};
use crate::save::EntityId;
use crate::solids::{self, Axis, PlatformId, PlatformKind};
use crate::weather::Wave;

/// Every map entity name that [`Traversal::load`] understands.
pub const HANDLED: [&str; 7] = [
    "dreamBlock",
    "booster",
    "infiniteStar",
    "cloud",
    "dashBlock",
    "bounceBlock",
    "wire",
];

/// How long the game pauses when a smashed dash block leaves the room.
pub const SMASH_FREEZE: f32 = 0.05;

/// How often bubbles and clouds leave particles behind as they carry someone.
const TRAIL_INTERVAL: f32 = 0.02;

/// What such a particle takes from the level's stream: place, size, flight and
/// spin.
const BLOB_DRAWS: u32 = 7;

/// How fast a bubble moves to a player inside it.
const BOOSTER_FOLLOW_SPEED: f32 = 80.0;
const BOOSTER_RADIUS: f32 = 10.0;
const BOOSTER_REUSE_TIME: f32 = 0.45;
const BOOSTER_RESPAWN_TIME: f32 = 1.0;
/// Where the bubble is drawn around the player.
const BOOSTER_RIDER_OFFSET: Vec2 = vec2(0.0, -2.0);

const FEATHER_SIZE: f32 = 20.0;
const FEATHER_RESPAWN_TIME: f32 = 3.0;

const CLOUD_SINK_SPEED: f32 = 180.0;
const CLOUD_ACCEL: f32 = 1200.0;
const CLOUD_RETURN_ACCEL: f32 = 600.0;
const CLOUD_THROW: f32 = -200.0;
const CLOUD_LIFT: f32 = -220.0;
const CLOUD_RESPAWN_TIME: f32 = 2.5;

/// How long a dream block stays dark before it starts to wake, and how long it
/// then stays white.
const WAKE_DELAY: f32 = 1.0;
const WAKE_HOLD: f32 = 0.5;
/// How often the screen shakes while the white falls away.
const WAKE_SHAKE_INTERVAL: f32 = 0.1;

const BOUNCE_WIND_UP: f32 = 10.0;
const BOUNCE_ICE_WIND_UP: f32 = 16.0;
const BOUNCE_DISTANCE: f32 = 24.0;
const BOUNCE_LIFT_X_MULT: f32 = 0.75;
const BOUNCE_ICE_SPEED_MULT: f32 = 0.333;
const BOUNCE_END_TIME: f32 = 0.05;
const BOUNCE_RESPAWN_TIME: f32 = 1.6;
const BOUNCE_REFORM_TIME: f32 = 0.35;

const DREAM_TRAVEL_LOOP: &str = "event:/char/madeline/dreamblock_travel";
const RED_LOOP: &str = "event:/game/05_mirror_temple/redbooster_move";
const FLIGHT_LOOP: &str = "event:/game/06_reflection/feather_state_loop";
const FLIGHT_WARNING: &str = "event:/game/06_reflection/feather_state_warning";
/// Seconds of flight left when the warning starts.
const FLIGHT_WARNING_TIME: f32 = 0.5;
/// A flight with no direction held slows down to this speed.
const FLIGHT_SLOW_SPEED: f32 = 91.0;

// The game's Mono runtime works out a whole expression in `f64` and rounds
// only what it stores or passes on. These do the same, or the port would drift
// from it by a bit or so.

fn per_tick(rate: f32, mult: f64) -> f32 {
    (f64::from(rate) * mult * f64::from(DELTA)) as f32
}

fn approach(value: f32, target: f32, step: f32) -> f32 {
    if value > target {
        (value - step).max(target)
    } else {
        (value + step).min(target)
    }
}

fn minus(a: Vec2, b: Vec2) -> Vec2 {
    vec2(a.x - b.x, a.y - b.y)
}

fn approach_point(value: Vec2, target: Vec2, step: f32) -> Vec2 {
    if step == 0.0 || value == target {
        return value;
    }
    let left = minus(target, value);
    if left.length() < step {
        return target;
    }
    value + scaled_to(left, 1.0) * step
}

/// `vector` made this long, or zero if it has no direction.
fn scaled_to(vector: Vec2, length: f32) -> Vec2 {
    if vector == Vec2::ZERO {
        return vector;
    }
    // Multiplying by the inverse, as FNA does, rounds unlike dividing.
    vector * (1.0 / vector.length()) * length
}

fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    let (from, to) = (f64::from(from), f64::from(to));
    (from + (to - from) * f64::from(amount)) as f32
}

fn distance_squared(a: Vec2, b: Vec2) -> f32 {
    let (x, y) = (f64::from(a.x - b.x), f64::from(a.y - b.y));
    (x * x + y * y) as f32
}

fn to_player(rect: solids::Rect) -> Rect {
    Rect::new(rect.x, rect.y, rect.width, rect.height)
}

fn to_solids(rect: Rect) -> solids::Rect {
    solids::Rect::new(rect.x, rect.y, rect.width, rect.height)
}

/// Something for the caller to show, play or record. Unless it says otherwise,
/// it has already taken effect on the player and the platforms.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Sound {
        event: &'static str,
        position: Vec2,
    },
    /// Play this event until it is stopped. It follows the player. Starting
    /// one that already plays starts it over.
    LoopStarted(&'static str),
    /// Set a parameter of a loop that is playing.
    LoopSet {
        event: &'static str,
        parameter: &'static str,
        value: f32,
    },
    LoopStopped(&'static str),
    /// Pause the game for this many seconds.
    Freeze(f32),
    /// Shake the screen at random. While the white falls off a waking dream
    /// block, the original also throws up sparks along the white's lower edge
    /// each time: see [`DreamBlock::falling_edge`].
    Shake,
    /// A dash block burst into pieces of this tile, away from the player.
    DashBlockBroke {
        rect: solids::Rect,
        tile: char,
    },
    /// Add this to the session's `do_not_load`: it never comes back.
    Gone(EntityId),
    /// Hide or show what is fixed to this platform. Hidden things hurt nobody.
    /// The platform itself is already off or on.
    FixturesShown {
        platform: PlatformId,
        shown: bool,
    },
    /// The player was taken out of this dream block. Pass it on as
    /// [`World::left_dream_block`] would, before anything else moves. It is not
    /// done yet, as only the caller knows which platform the id means.
    LeftDreamBlock(SolidId),
    /// The player left Farewell's hub for good. The original fades the room to
    /// white, and plays `event:/new_content/timeline_bubble_to_remembered`
    /// after two seconds.
    LeftHub,
}

/// Seconds, eased back and forth between two points.
#[derive(Clone, Copy, Debug)]
struct Drift {
    from: Vec2,
    to: Vec2,
    duration: f32,
    left: f32,
    back: bool,
}

#[derive(Clone, Debug)]
pub struct DreamBlock {
    pub(crate) seed: i32,
    pub platform: PlatformId,
    /// Vanishes after one dash through it.
    pub one_use: bool,
    /// Drawn behind everything else.
    pub below: bool,
    /// Drawn with the bright colours of a block that can be dashed through. One
    /// that wakes up turns bright before the player learns the dash.
    pub awake: bool,
    /// How opaque the white over the block is.
    pub white: f32,
    /// How much of the block's height the white covers, from the top.
    pub white_height: f32,
    /// Drawn off its place, by -1, -1, 0, 1 or 1 pixels at random on each axis.
    /// The original picks anew every 0.02 seconds.
    pub shaking: bool,
    waking: Option<Waking>,
    wobble: f32,
    /// Only blocks loaded once the player can dream dash have this. The
    /// original starts no block moving in the middle of a room, either.
    drift: Option<Drift>,
}

/// How far a dream block has come in waking up.
#[derive(Clone, Copy, Debug)]
struct Waking {
    /// Seconds to wait before the next step. The step itself comes a tick after
    /// they run out, as in the original's coroutines.
    wait: f32,
    step: WakeStep,
}

#[derive(Clone, Copy, Debug)]
enum WakeStep {
    Start,
    /// Turns white. Counts up to 1.
    Whitening(f32),
    /// Turns bright under the white.
    Wake,
    /// The white falls away. Counts down from 1 at half speed.
    Falling(f32),
    /// What is left of it fades.
    Fading,
}

impl DreamBlock {
    /// Where the lower edge of the falling white is, from the top of the block
    /// of this height.
    pub fn falling_edge(&self, height: i32) -> Option<f32> {
        let step = self.waking.map(|waking| waking.step);
        matches!(step, Some(WakeStep::Falling(_))).then(|| height as f32 * self.white_height)
    }

    fn wake(&mut self) {
        self.awake = true;
        self.white = 0.0;
        self.white_height = 0.0;
        self.shaking = false;
    }

    fn update_waking(&mut self, effects: &mut Effects) {
        let delta = effects.delta;
        let Some(mut waking) = self.waking else {
            return;
        };
        if waking.wait > 0.0 {
            waking.wait -= delta;
            self.waking = Some(waking);
            return;
        }
        let minus_tick =
            |value: f32, rate: f64| (f64::from(value) - f64::from(delta) * rate) as f32;
        // Some steps go on to the next within the same tick.
        self.waking = loop {
            match waking.step {
                WakeStep::Start => {
                    waking.wait = WAKE_DELAY;
                    waking.step = WakeStep::Whitening(0.0);
                }
                WakeStep::Whitening(passed) if passed < 1.0 => {
                    self.shaking = true;
                    self.white = f64::from(passed).powi(3) as f32;
                    waking.step = WakeStep::Whitening(passed + delta);
                }
                WakeStep::Whitening(_) => {
                    self.shaking = false;
                    waking.wait = WAKE_HOLD;
                    waking.step = WakeStep::Wake;
                }
                WakeStep::Wake => {
                    self.wake();
                    self.white = 1.0;
                    waking.step = WakeStep::Falling(1.0);
                    continue;
                }
                WakeStep::Falling(left) if left > 0.0 => {
                    self.white_height = left;
                    if effects.is_due(WAKE_SHAKE_INTERVAL) {
                        effects.list.push(Effect::Shake);
                    }
                    waking.step = WakeStep::Falling(minus_tick(left, 0.5));
                }
                WakeStep::Falling(_) => {
                    waking.step = WakeStep::Fading;
                    continue;
                }
                WakeStep::Fading if self.white > 0.0 => {
                    self.white = minus_tick(self.white, 3.0);
                }
                WakeStep::Fading => break None,
            }
            break Some(waking);
        };
    }

    fn update(&mut self, mover: &mut Mover) {
        let delta = mover.effects.delta;
        self.update_waking(mover.effects);
        if self.awake {
            self.wobble += mover.effects.delta * 2.0;
            if self.wobble > 1.0 {
                self.wobble = 0.0;
                mover.effects.draws += 1;
            }
        }
        if let Some(drift) = &mut self.drift {
            drift.left -= delta;
            let left = drift.left.max(0.0) / drift.duration;
            let percent = if drift.back { left } else { 1.0 - left };
            let turned = f64::from(std::f32::consts::PI) * f64::from(percent);
            let eased = (-f64::from(turned.cos() as f32) / 2.0 + 0.5) as f32;
            let to = vec2(
                lerp(drift.from.x, drift.to.x, eased),
                lerp(drift.from.y, drift.to.y, eased),
            );
            if drift.left <= 0.0 {
                drift.left = drift.duration;
                drift.back = !drift.back;
            }
            mover.move_to(self.platform, to, None);
        }
        // The original clears this after the move, so nobody who jumps off a
        // tick later gets a push from the block itself.
        mover.platform(self.platform).lift_speed = [0.0; 2];
    }
}

/// How to draw a [`Booster`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bubble {
    Waiting,
    /// The player is inside and has yet to dash.
    Entered,
    /// Around a dashing player.
    Riding,
    /// Popped, with only an outline left.
    Popped,
}

#[derive(Clone, Debug)]
pub struct Booster {
    pub position: Vec2,
    /// Keeps going until it hits something.
    pub red: bool,
    pub bubble: Bubble,
    /// Where to draw the bubble, from `position`.
    pub offset: Vec2,
    /// Leads out of Farewell's hub when launched upwards.
    hub: bool,
    /// Has done so, and now allows no way out.
    leaving_hub: bool,
    /// A dash out of this booster still runs.
    riding: bool,
    /// The ride is a red dash, which any other dash ends. It need not be, even
    /// for a red booster: one that a bounce threw the player out of still
    /// claims their next dash.
    red_dash: bool,
    reuse_timer: f32,
    respawn_timer: f32,
}

impl Booster {
    /// Whether to draw the outline that marks where it will come back.
    pub fn shows_outline(&self) -> bool {
        self.riding || self.respawn_timer > 0.0
    }

    /// Whether the player dashed again out of this booster's red dash. Their
    /// dash direction is zero until the new dash starts.
    fn dashed_out_of(&self, player: &Player) -> bool {
        self.red_dash && player.state() == State::Dash && player.dash_direction() != Vec2::ZERO
    }

    fn center(&self) -> Vec2 {
        self.position + vec2(0.0, 2.0)
    }

    fn overlaps(&self, rect: Rect) -> bool {
        let center = self.center();
        let nearest = vec2(
            center.x.clamp(rect.x as f32, rect.right() as f32),
            center.y.clamp(rect.y as f32, rect.bottom() as f32),
        );
        distance_squared(center, nearest) < BOOSTER_RADIUS * BOOSTER_RADIUS
    }

    /// Picks between the red bubble's sound and the green one's.
    fn sound(&self, red: &'static str, green: &'static str) -> &'static str {
        if self.red { red } else { green }
    }

    fn touch(
        &mut self,
        id: BoosterId,
        world: &mut Solids,
        player: &mut Player,
        effects: &mut Effects,
    ) {
        let used = self.respawn_timer > 0.0
            || self.reuse_timer > 0.0
            || self.riding && !self.dashed_out_of(player);
        if used || !self.overlaps(player.hitbox()) {
            return;
        }
        self.reuse_timer = BOOSTER_REUSE_TIME;
        self.bubble = Bubble::Entered;
        player.boost(world, id, self.center(), self.red);
        let sound = self.sound(
            "event:/game/05_mirror_temple/redbooster_enter",
            "event:/game/04_cliffside/greenbooster_enter",
        );
        effects.sound(sound, self.position);
    }

    fn launch(&mut self, direction: Vec2, hub_locked: bool, effects: &mut Effects) {
        self.riding = true;
        // A red dash cut short before it set off has no direction.
        self.red_dash = direction == Vec2::ZERO;
        self.bubble = Bubble::Riding;
        let sound = self.sound(
            "event:/game/05_mirror_temple/redbooster_dash",
            "event:/game/04_cliffside/greenbooster_dash",
        );
        effects.sound(sound, self.position);
        if self.red {
            effects.start_loop(RED_LOOP);
        }
        if self.hub && direction.y < 0.0 && !hub_locked {
            self.leaving_hub = true;
            effects.list.push(Effect::LeftHub);
        }
    }

    fn release(&mut self, effects: &mut Effects) {
        let sound = self.sound(
            "event:/game/05_mirror_temple/redbooster_end",
            "event:/game/04_cliffside/greenbooster_end",
        );
        effects.sound(sound, self.position + self.offset);
        if self.red {
            effects.stop_loop(RED_LOOP);
        }
        self.bubble = Bubble::Popped;
        self.riding = false;
        self.reuse_timer = 0.0;
        self.respawn_timer = BOOSTER_RESPAWN_TIME;
    }

    fn update(&mut self, player: Option<&Player>, caught: bool, effects: &mut Effects) {
        let delta = effects.delta;
        if self.riding {
            let rides = |player: &&Player| {
                matches!(player.state(), State::Dash | State::RedDash)
                    && !self.dashed_out_of(player)
            };
            let rider = player.filter(rides);
            if let Some(player) = rider {
                self.red_dash |= player.state() == State::RedDash;
                self.offset = minus(player.center() + BOOSTER_RIDER_OFFSET, self.position);
            }
            if rider.is_some() || caught {
                if effects.is_due(TRAIL_INTERVAL) {
                    effects.draws += 2 * BLOB_DRAWS;
                }
            } else {
                self.release(effects);
            }
        }
        self.reuse_timer -= delta;
        if self.respawn_timer > 0.0 {
            self.respawn_timer -= delta;
            if self.respawn_timer <= 0.0 {
                self.bubble = Bubble::Waiting;
                self.offset = Vec2::ZERO;
                let sound = self.sound(
                    "event:/game/05_mirror_temple/redbooster_reappear",
                    "event:/game/04_cliffside/greenbooster_reappear",
                );
                effects.sound(sound, self.position);
                // A ring of plain particles.
                effects.draws += 12 * 6;
            }
        }
        let inside = player.filter(|player| self.overlaps(player.hitbox()));
        if !self.riding && self.respawn_timer <= 0.0 {
            let target = inside.map_or(Vec2::ZERO, |player| {
                minus(player.center() + BOOSTER_RIDER_OFFSET, self.position)
            });
            self.offset = approach_point(self.offset, target, BOOSTER_FOLLOW_SPEED * delta);
        }
        if self.bubble == Bubble::Entered && !self.riding && inside.is_none() {
            self.bubble = Bubble::Waiting;
        }
    }
}

#[derive(Clone, Debug)]
pub struct Feather {
    pub position: Vec2,
    /// In a bubble that only a dash can break. Anyone else bounces off.
    pub shielded: bool,
    single_use: bool,
    /// Whether it is there to take.
    pub present: bool,
    respawn_timer: f32,
    /// Opacity of its light. It has no say in anything but the picture.
    pub glow: f32,
    /// Moves its image and bloom, but not its light. Only for the picture too.
    sway: Wave,
}

impl Feather {
    /// How far below `position` its image and bloom are.
    pub(crate) fn sway(&self) -> f32 {
        self.sway.value * SWAY_HEIGHT
    }

    /// Whether to draw the outline that marks where it will come back.
    pub fn is_returning(&self) -> bool {
        self.respawn_timer > 0.0
    }

    fn overlaps(&self, rect: Rect) -> bool {
        let half = FEATHER_SIZE / 2.0;
        self.position.x - half < rect.right() as f32
            && self.position.x + half > rect.x as f32
            && self.position.y - half < rect.bottom() as f32
            && self.position.y + half > rect.y as f32
    }

    fn touch(&mut self, world: &mut Solids, player: &mut Player, effects: &mut Effects) {
        if !self.present || !self.overlaps(player.hitbox()) {
            return;
        }
        if self.shielded && !player.is_dash_attacking() {
            player.point_bounce(world, self.position);
            effects.sound(
                "event:/game/06_reflection/feather_bubble_bounce",
                self.position,
            );
            return;
        }
        let was_flying = player.state() == State::Fly;
        player.start_flight(world);
        let sound = match (self.shielded, was_flying) {
            (true, true) => "event:/game/06_reflection/feather_bubble_renew",
            (true, false) => "event:/game/06_reflection/feather_bubble_get",
            (false, true) => "event:/game/06_reflection/feather_renew",
            (false, false) => "event:/game/06_reflection/feather_get",
        };
        effects.sound(sound, self.position);
        effects.list.push(Effect::Shake);
        self.present = false;
        if !self.single_use {
            self.respawn_timer = FEATHER_RESPAWN_TIME;
        }
    }

    fn update(&mut self, effects: &mut Effects) {
        let delta = effects.delta;
        if self.respawn_timer > 0.0 {
            self.respawn_timer -= delta;
            if self.respawn_timer <= 0.0 {
                self.present = true;
                effects.sound("event:/game/06_reflection/feather_reappear", self.position);
            }
        }
        self.sway.update(SWAY_FREQUENCY, delta);
        let shown = f32::from(u8::from(self.present));
        self.glow = crate::runtime::calc::approach(self.glow, shown, 4.0 * delta);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum CloudState {
    Waiting,
    /// Sinking under the player, then throwing them up.
    Moving,
    Returning,
    Gone {
        timer: f32,
    },
}

#[derive(Clone, Debug)]
pub struct Cloud {
    pub platform: PlatformId,
    /// Breaks up after one throw.
    pub fragile: bool,
    /// The side chapters' clouds are narrower.
    pub small: bool,
    start_y: f32,
    speed: f32,
    state: CloudState,
}

impl Cloud {
    /// Whether to draw it at all.
    pub fn is_visible(&self, world: &solids::World) -> bool {
        world
            .platform(self.platform)
            .is_some_and(|platform| platform.collidable)
    }

    fn update(&mut self, mover: &mut Mover) {
        let delta = mover.effects.delta;
        let platform = mover.platform(self.platform);
        platform.lift_speed = [0.0; 2];
        let (rect, collidable) = (to_player(platform.rect), platform.collidable);
        let at = vec2(rect.x as f32 + rect.width as f32 / 2.0, rect.y as f32);
        let ridden = collidable && mover.player_rides_jump_through(rect);

        match &mut self.state {
            CloudState::Gone { timer } => {
                *timer -= delta;
                if *timer <= 0.0 {
                    self.state = CloudState::Waiting;
                    self.speed = 0.0;
                    let platform = mover.platform(self.platform);
                    platform.collidable = true;
                    // The remainder stays, as in the original.
                    platform.rect.y = self.start_y as i32;
                    let event = "event:/game/04_cliffside/cloud_pink_reappear";
                    mover.effects.sound(event, vec2(at.x, self.start_y));
                }
            }
            CloudState::Waiting => {
                if ridden {
                    self.speed = CLOUD_SINK_SPEED;
                    self.state = CloudState::Moving;
                    let event = if self.fragile {
                        "event:/game/04_cliffside/cloud_pink_boost"
                    } else {
                        "event:/game/04_cliffside/cloud_blue_boost"
                    };
                    mover.effects.sound(event, at);
                }
            }
            CloudState::Returning => {
                self.speed = approach(self.speed, CLOUD_SINK_SPEED, CLOUD_RETURN_ACCEL * delta);
                let from = mover.exact_position(self.platform).y;
                let to = approach(from, self.start_y, self.speed * delta);
                mover.move_axis(self.platform, Axis::Y, to - from, None);
                if mover.exact_position(self.platform).y == self.start_y {
                    self.state = CloudState::Waiting;
                    self.speed = 0.0;
                }
            }
            CloudState::Moving => {
                if self.fragile && !ridden {
                    mover.platform(self.platform).collidable = false;
                }
                if self.speed < 0.0 && mover.effects.is_due(TRAIL_INTERVAL) {
                    mover.effects.draws += BLOB_DRAWS;
                }
                let change = f64::from(CLOUD_ACCEL) * f64::from(delta);
                if at.y >= self.start_y {
                    self.speed = (f64::from(self.speed) - change) as f32;
                } else {
                    self.speed = (f64::from(self.speed) + change) as f32;
                    if self.speed >= -100.0 {
                        if ridden && let Some(player) = &mut mover.player {
                            player.speed.y = CLOUD_THROW;
                        }
                        if self.fragile {
                            mover.platform(self.platform).collidable = false;
                            self.state = CloudState::Gone {
                                timer: CLOUD_RESPAWN_TIME,
                            };
                        } else {
                            self.state = CloudState::Returning;
                        }
                    }
                }
                let lift = if self.speed < 0.0 {
                    CLOUD_LIFT
                } else {
                    self.speed
                };
                mover.move_axis(self.platform, Axis::Y, self.speed * delta, Some(lift));
            }
        }
    }
}

/// A solid that a dash smashes.
#[derive(Clone, Debug)]
pub struct DashBlock {
    pub platform: PlatformId,
    /// Tileset, as in the room's terrain.
    pub tile: char,
    /// Drawn as if joined to the terrain around it.
    pub blend_in: bool,
    /// Once broken, it stays so for the session.
    permanent: bool,
    /// Whether a plain dash breaks it. A red bubble always does.
    can_dash: bool,
    id: EntityId,
    broken: bool,
}

impl DashBlock {
    fn dashed(
        &mut self,
        world: &mut solids::World,
        red: bool,
        effects: &mut Effects,
    ) -> DashCollision {
        if !self.can_dash && !red {
            return DashCollision::Normal;
        }
        self.smash(world, effects);
        DashCollision::Rebound
    }

    fn smash(&mut self, world: &mut solids::World, effects: &mut Effects) {
        let platform = world
            .platform_mut(self.platform)
            .expect("it is there until it breaks");
        platform.collidable = false;
        let rect = platform.rect;
        self.broken = true;
        let sound = match self.tile {
            '1' => "event:/game/general/wall_break_dirt",
            '3' => "event:/game/general/wall_break_ice",
            '9' => "event:/game/general/wall_break_wood",
            _ => "event:/game/general/wall_break_stone",
        };
        effects.sound(sound, vec2(rect.x as f32, rect.y as f32));
        effects.list.push(Effect::DashBlockBroke {
            rect,
            tile: self.tile,
        });
        if self.permanent {
            effects.list.push(Effect::Gone(self.id.clone()));
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum BounceState {
    Waiting,
    WindingUp,
    Bouncing,
    Ending { timer: f32 },
    Broken { timer: f32 },
}

/// The core's blocks. Hot ones throw the player, cold ones crumble.
#[derive(Clone, Debug)]
pub struct BounceBlock {
    pub platform: PlatformId,
    /// How it looks and acts. It follows the core only while at rest.
    pub ice: bool,
    start: Vec2,
    state: BounceState,
    direction: Vec2,
    speed: f32,
    /// Until it is whole again after it comes back.
    reform_timer: f32,
}

impl BounceBlock {
    /// Whether to draw it as a block. While it reforms it already is solid.
    pub fn is_whole(&self) -> bool {
        !matches!(self.state, BounceState::Broken { .. }) && self.reform_timer <= 0.0
    }

    /// Finds how a player on top of or clinging to the block pushes it.
    fn push(&self, mover: &mut Mover) -> Option<Vec2> {
        let rect = to_player(mover.platform(self.platform).rect);
        let center = vec2(
            rect.x as f32 + rect.width as f32 / 2.0,
            rect.y as f32 + rect.height as f32 / 2.0,
        );
        let player = mover.player.as_ref()?;
        let touches = |x, y| rect.offset(x, y).overlaps(player.hitbox());
        let clings = |facing| player.state() == State::Climb && player.facing == facing;
        let holds = touches(0, -1) && player.speed.y >= 0.0
            || touches(1, 0) && clings(Facing::Left)
            || touches(-1, 0) && clings(Facing::Right);
        holds.then(|| {
            if self.ice {
                vec2(0.0, -1.0)
            } else {
                scaled_to(minus(player.center(), center), 1.0)
            }
        })
    }

    /// Moves towards `target` and returns the lift that gives.
    fn head_for(&self, mover: &mut Mover, target: Vec2, step: f32, lift: f32) -> Vec2 {
        let from = mover.exact_position(self.platform);
        let to = approach_point(from, target, step);
        let mut lift = scaled_to(minus(to, from), lift);
        lift.x *= BOUNCE_LIFT_X_MULT;
        mover.move_to(self.platform, to, Some(lift));
        lift
    }

    /// Returns whether the block has just come back.
    fn update(&mut self, mover: &mut Mover, cold: bool, others: &[solids::Rect]) -> bool {
        let delta = mover.effects.delta;
        if self.reform_timer > 0.0 {
            self.reform_timer -= delta;
            if self.reform_timer <= 0.0 {
                mover.show_fixtures(self.platform, true);
            }
        }
        mover.platform(self.platform).lift_speed = [0.0; 2];
        match self.state {
            BounceState::Waiting => {
                self.ice = cold;
                self.speed = approach(self.speed, 100.0, 400.0 * delta);
                self.head_for(mover, self.start, self.speed * delta, self.speed);
                if let Some(direction) = self.push(mover) {
                    self.speed = 80.0;
                    self.direction = direction;
                    self.state = BounceState::WindingUp;
                    let event = if self.ice {
                        "event:/game/09_core/iceblock_touch"
                    } else {
                        "event:/game/09_core/bounceblock_touch"
                    };
                    mover.sound_at(self.platform, event);
                }
            }
            BounceState::WindingUp => {
                if let Some(direction) = self.push(mover) {
                    self.direction = direction;
                }
                let (max, mult, distance) = if self.ice {
                    (35.0, BOUNCE_ICE_SPEED_MULT, BOUNCE_ICE_WIND_UP)
                } else {
                    (40.0, 1.0, BOUNCE_WIND_UP)
                };
                self.speed = approach(self.speed, max, 600.0 * delta);
                let target = minus(self.start, self.direction * distance);
                let step = per_tick(self.speed, mult.into());
                self.head_for(mover, target, step, self.speed * mult);
                let at = mover.exact_position(self.platform);
                if distance_squared(at, target) <= 2.0 {
                    self.speed = 0.0;
                    if self.ice {
                        self.shatter(mover);
                    } else {
                        self.state = BounceState::Bouncing;
                    }
                }
            }
            BounceState::Bouncing => {
                self.speed = approach(self.speed, 140.0, 800.0 * delta);
                let target = self.start + self.direction * BOUNCE_DISTANCE;
                let lift = (self.speed * 3.0).min(200.0);
                let lift = self.head_for(mover, target, self.speed * delta, lift);
                if mover.exact_position(self.platform) == target || self.push(mover).is_none() {
                    self.state = BounceState::Ending {
                        timer: BOUNCE_END_TIME,
                    };
                    self.speed = 0.0;
                    if self.push(mover).is_some()
                        && let Some(player) = &mut mover.player
                    {
                        let world = &mut Solids {
                            world: mover.world,
                            calls: mover.calls,
                        };
                        player.throw(world, lift);
                    }
                }
            }
            BounceState::Ending { timer } => {
                let timer = timer - delta;
                self.state = BounceState::Ending { timer };
                if timer <= 0.0 {
                    mover.sound_at(self.platform, "event:/game/09_core/bounceblock_break");
                    self.shatter(mover);
                }
            }
            BounceState::Broken { timer } if timer > 0.0 => {
                self.state = BounceState::Broken {
                    timer: timer - delta,
                };
            }
            BounceState::Broken { .. } => return self.come_back(mover, cold, others),
        }
        false
    }

    fn shatter(&mut self, mover: &mut Mover) {
        self.state = BounceState::Broken {
            timer: BOUNCE_RESPAWN_TIME,
        };
        mover.platform(self.platform).collidable = false;
        mover.show_fixtures(self.platform, false);
    }

    /// Comes back unless something is in the way.
    fn come_back(&mut self, mover: &mut Mover, cold: bool, others: &[solids::Rect]) -> bool {
        let mut rect = mover.platform(self.platform).rect;
        (rect.x, rect.y) = (self.start.x as i32, self.start.y as i32);
        let on_player = mover
            .player
            .as_ref()
            .is_some_and(|player| player.hitbox().overlaps(to_player(rect)));
        let on_other = others.iter().any(|other| other.overlaps(rect));
        if on_player || on_other || mover.world.solid_at(rect).is_some() {
            return false;
        }
        self.ice = cold;
        let platform = mover.platform(self.platform);
        platform.rect = rect;
        platform.collidable = true;
        self.state = BounceState::Waiting;
        self.reform_timer = BOUNCE_REFORM_TIME;
        let event = if self.ice {
            "event:/game/09_core/iceblock_reappear"
        } else {
            "event:/game/09_core/bounceblock_reappear"
        };
        mover.sound_at(self.platform, event);
        true
    }
}

/// A hanging rope or cable. It touches nothing.
#[derive(Clone, Debug, PartialEq)]
pub struct Rope {
    pub from: Vec2,
    pub to: Vec2,
    /// Drawn in front of the player.
    pub above: bool,
}

impl Rope {
    pub const COLOR: [u8; 3] = [0x59, 0x58, 0x66];

    /// The points to join with lines. `sway` moves the lowest part, in pixels:
    /// it is zero when there is no wind.
    pub fn points(&self, sway: Vec2) -> [Vec2; 17] {
        let middle = (self.from + self.to) * 0.5 + vec2(0.0, 24.0) + sway;
        std::array::from_fn(|i| {
            let along = i as f32 / 16.0;
            let left = 1.0 - along;
            self.from * (left * left) + middle * (2.0 * left * along) + self.to * (along * along)
        })
    }
}

/// One of a room's objects, in the order the map lists them.
#[derive(Clone, Debug)]
pub enum Object {
    DreamBlock(DreamBlock),
    Booster(Booster),
    Feather(Feather),
    Cloud(Cloud),
    DashBlock(DashBlock),
    BounceBlock(BounceBlock),
}

impl Object {
    fn platform(&self) -> Option<PlatformId> {
        match self {
            Object::DreamBlock(block) => Some(block.platform),
            Object::Cloud(cloud) => Some(cloud.platform),
            Object::DashBlock(block) => Some(block.platform),
            Object::BounceBlock(block) => Some(block.platform),
            Object::Booster(_) | Object::Feather(_) => None,
        }
    }

    /// Lower numbers update first. The player is at 0.
    fn depth(&self) -> i32 {
        match self {
            Object::DreamBlock(block) if block.below => -5000,
            Object::Feather(_) => -1,
            Object::Booster(_) => 8500,
            Object::Cloud(_) | Object::BounceBlock(_) => 9000,
            Object::DreamBlock(_) => 11_000,
            Object::DashBlock(_) => 12_999,
        }
    }
}

/// What the caller has yet to hear, and the loops now playing.
#[derive(Clone, Debug, Default)]
struct Effects {
    list: Vec<Effect>,
    loops: Vec<&'static str>,
    /// Whether the flight loop has its slow sound.
    slow_flight: bool,
    /// Numbers that particles and dream blocks take from the level's stream.
    draws: u32,
    clock: f32,
    delta: f32,
}

impl Effects {
    fn is_due(&self, interval: f32) -> bool {
        crate::runtime::calc::scene_interval(self.clock, self.delta, interval)
    }

    fn sound(&mut self, event: &'static str, position: Vec2) {
        self.list.push(Effect::Sound { event, position });
    }

    fn is_playing(&self, event: &'static str) -> bool {
        self.loops.contains(&event)
    }

    fn start_loop(&mut self, event: &'static str) {
        if !self.is_playing(event) {
            self.loops.push(event);
        }
        self.list.push(Effect::LoopStarted(event));
    }

    fn stop_loop(&mut self, event: &'static str) {
        if self.is_playing(event) {
            self.loops.retain(|playing| *playing != event);
            self.list.push(Effect::LoopStopped(event));
        }
    }

    fn set_slow_flight(&mut self, slow: bool) {
        self.slow_flight = slow;
        self.list.push(Effect::LoopSet {
            event: FLIGHT_LOOP,
            parameter: "feather_speed",
            value: if slow { 0.0 } else { 1.0 },
        });
    }

    /// Starts and stops the sounds of the player's state.
    fn follow(&mut self, player: &Player) {
        let dreaming = player.state() == State::DreamDash;
        if dreaming != self.is_playing(DREAM_TRAVEL_LOOP) {
            if dreaming {
                self.sound("event:/char/madeline/dreamblock_enter", player.center());
                self.start_loop(DREAM_TRAVEL_LOOP);
            } else {
                self.stop_loop(DREAM_TRAVEL_LOOP);
                self.sound("event:/char/madeline/dreamblock_exit", player.center());
            }
        }
        let flying = player.state() == State::Fly;
        if flying != self.is_playing(FLIGHT_LOOP) {
            if flying {
                self.start_loop(FLIGHT_LOOP);
                self.set_slow_flight(false);
            } else {
                self.sound(
                    "event:/game/06_reflection/feather_state_end",
                    player.center(),
                );
                self.stop_loop(FLIGHT_WARNING);
                self.stop_loop(FLIGHT_LOOP);
            }
        }
        // `None` until the feather has unfolded.
        if let Some(left) = player.flight_time() {
            // The original goes by the direction held. The speed follows that
            // within three ticks.
            let slow = player.speed.length() <= FLIGHT_SLOW_SPEED;
            if slow != self.slow_flight {
                self.set_slow_flight(slow);
            }
            if left <= FLIGHT_WARNING_TIME && !self.is_playing(FLIGHT_WARNING) {
                self.start_loop(FLIGHT_WARNING);
            }
        }
    }
}

/// What the player reported while one of the objects acted on them.
enum Call {
    BoosterDashed(BoosterId, Vec2),
    BoosterReleased(BoosterId),
    LeftDreamBlock(SolidId),
}

/// The platforms as the player sees them while an object acts on them. Only
/// collision matters then, so everything else keeps its default. The object is
/// borrowed for as long, so what the player reports has to wait in `calls`.
struct Solids<'a> {
    world: &'a solids::World,
    calls: &'a mut Vec<Call>,
}

impl World for Solids<'_> {
    fn bounds(&self) -> Rect {
        Rect::default()
    }

    fn solid_in(&self, area: Rect) -> Option<SolidId> {
        self.world.solid_at(to_solids(area)).map(|_| SolidId(0))
    }

    fn solid(&self, _: SolidId) -> Option<Solid> {
        None
    }

    fn jump_throughs_in(&self, area: Rect) -> Vec<Rect> {
        self.world
            .one_ways_at(to_solids(area))
            .map(|platform| to_player(platform.rect))
            .collect()
    }

    fn left_dream_block(&mut self, block: SolidId) {
        self.calls.push(Call::LeftDreamBlock(block));
    }

    fn booster_dashed(&mut self, booster: BoosterId, direction: Vec2) {
        self.calls.push(Call::BoosterDashed(booster, direction));
    }

    fn booster_released(&mut self, booster: BoosterId) {
        self.calls.push(Call::BoosterReleased(booster));
    }
}

/// Moves platforms, and the player with them.
struct Mover<'a> {
    world: &'a mut solids::World,
    player: Option<&'a mut Player>,
    input: &'a PlayerInput,
    effects: &'a mut Effects,
    calls: &'a mut Vec<Call>,
}

impl Mover<'_> {
    fn platform(&mut self, id: PlatformId) -> &mut solids::Platform {
        self.world
            .platform_mut(id)
            .expect("objects outlive their platforms")
    }

    fn exact_position(&mut self, id: PlatformId) -> Vec2 {
        let platform = self.platform(id);
        let [x, y] = platform.remainder;
        vec2(platform.rect.x as f32 + x, platform.rect.y as f32 + y)
    }

    fn player_rides_jump_through(&self, rect: Rect) -> bool {
        self.player
            .as_ref()
            .is_some_and(|player| player.is_riding_jump_through(rect))
    }

    fn sound_at(&mut self, id: PlatformId, event: &'static str) {
        let rect = self.platform(id).rect;
        let center = vec2(
            rect.x as f32 + rect.width as f32 / 2.0,
            rect.y as f32 + rect.height as f32 / 2.0,
        );
        self.effects.sound(event, center);
    }

    fn show_fixtures(&mut self, platform: PlatformId, shown: bool) {
        self.effects
            .list
            .push(Effect::FixturesShown { platform, shown });
    }

    /// Moves along both axes, one after the other. Without a `lift`, that is
    /// the speed of the move.
    fn move_to(&mut self, id: PlatformId, to: Vec2, lift: Option<Vec2>) {
        let x = to.x - self.exact_position(id).x;
        self.move_axis(id, Axis::X, x, lift.map(|lift| lift.x));
        let y = to.y - self.exact_position(id).y;
        self.move_axis(id, Axis::Y, y, lift.map(|lift| lift.y));
    }

    fn move_axis(&mut self, id: PlatformId, axis: Axis, amount: f32, lift: Option<f32>) {
        let delta = self.effects.delta;
        let from = to_player(self.platform(id).rect);
        let lift = lift.unwrap_or(amount / delta);
        // The player is not one of the world's actors, so nobody is crushed.
        let crushed = self.world.move_platform(id, axis, amount, lift, &mut []);
        debug_assert!(crushed.is_empty());

        let platform = self.platform(id);
        let pixels = (platform.rect.x - from.x, platform.rect.y - from.y);
        if !platform.collidable || pixels == (0, 0) {
            return;
        }
        let kind = platform.kind;
        let lift = vec2(platform.lift_speed[0], platform.lift_speed[1]);
        // It must not get in the way of a player it moves.
        platform.collidable = false;
        if let Some(player) = &mut self.player {
            let world = &mut Solids {
                world: self.world,
                calls: self.calls,
            };
            match kind {
                PlatformKind::Solid => player.solid_moved(world, self.input, from, pixels, lift),
                PlatformKind::OneWay => player.jump_through_moved(world, from, pixels, lift),
            }
        }
        self.platform(id).collidable = true;
    }
}

/// An object and its place in the update order: its depth, then who was given
/// that depth first.
#[derive(Clone, Debug)]
struct Placed {
    rank: (i32, u32),
    /// Never used again, not even in the rooms after this one: the player may
    /// remember a booster that is long gone.
    id: u32,
    object: Object,
}

/// One room's objects.
#[derive(Clone, Debug, Default)]
pub struct Traversal {
    objects: Vec<Placed>,
    ropes: Vec<Rope>,
    /// For the next id, and the next object to be given a depth.
    next: u32,
    /// What is left to update this tick, by id. The original sorts once, when
    /// a tick starts, so an object given a new depth waits for the next one.
    rest: Vec<u32>,
    /// The player was in a red dash when their update began.
    red_dash: bool,
    /// One of Badeline's orbs has just caught the player in the middle of a dash.
    /// In the original it does so after the boosters' turn, so that theirs only
    /// lets go on the next tick. Set this before each [`Traversal::update`].
    pub caught: bool,
    effects: Effects,
    /// Whether the player can dash through dream blocks. To change it, call
    /// [`Traversal::learn_dream_dash`].
    pub dream_dash: bool,
    /// Whether the core is cold. Bounce blocks notice when they are at rest.
    pub cold: bool,
    /// Whether a lock still holds the booster that leads out of Farewell's hub.
    pub hub_locked: bool,
    /// The hitboxes of the original's other actors that can be touched, none of
    /// which a broken bounce block comes back inside: Theo, jellyfish, seekers,
    /// pufferfish, doors and debris, and the player when a scene directs them
    /// and the calls below get `None`. A dead player does not count. Set this
    /// before each [`Traversal::before_player`].
    pub others: Vec<solids::Rect>,
}

/// What comes along when the player leaves for another room.
#[derive(Clone, Debug, Default)]
pub struct Ride {
    /// The bubble around the player.
    booster: Option<Placed>,
    next: u32,
    effects: Effects,
}

/// What [`Traversal::load`] needs to know about the session.
#[derive(Clone, Copy, Debug, Default)]
pub struct Setup<'a> {
    /// Whether the player can dash through dream blocks. Without it they are
    /// plain solids, and stand still.
    pub dream_dash: bool,
    /// Whether the core is cold.
    pub cold: bool,
    /// Whether this is a B-side or C-side.
    pub side_chapter: bool,
    /// The session's `do_not_load`.
    pub gone: &'a [EntityId],
}

impl Traversal {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        let boosters = self.objects.iter_mut().filter_map(|placed| match &mut placed.object {
            Object::Booster(booster) => Some(&mut booster.offset),
            _ => None,
        });
        tour.all("booster", boosters);
    }

    /// Loads `room` and adds its platforms to `world`. Pass the hitbox of the
    /// player who appears or walks in, as no dash block forms around them.
    /// `ride` comes from [`Traversal::into_ride`] of the room they left. Pass
    /// an empty one after a death.
    pub fn load(
        room: &Room,
        setup: Setup,
        world: &mut solids::World,
        player: Option<Rect>,
        ride: Ride,
    ) -> Traversal {
        let mut traversal = Traversal {
            next: ride.next,
            effects: ride.effects,
            dream_dash: setup.dream_dash,
            cold: setup.cold,
            ..Traversal::default()
        };
        traversal.objects.extend(ride.booster);
        for entity in &room.entities {
            if let Some(rope) = load_rope(room, entity) {
                traversal.ropes.push(rope);
            } else if let Some(object) = load_object(room, entity, setup, world, player) {
                traversal.add(object);
            }
        }
        traversal
    }

    fn add(&mut self, object: Object) {
        self.objects.push(Placed {
            rank: (object.depth(), self.next),
            id: self.next,
            object,
        });
        self.next += 1;
    }

    /// Puts a feather here that comes back after use, as a scene does.
    pub fn add_feather(&mut self, position: Vec2) {
        self.add(Object::Feather(Feather {
            position,
            shielded: false,
            single_use: false,
            present: true,
            respawn_timer: 0.0,
            glow: 1.0,
            sway: Wave::scattered(position.x, position.y),
        }));
    }

    pub fn remove_feathers(&mut self) {
        self.objects
            .retain(|placed| !matches!(placed.object, Object::Feather(_)));
    }

    /// Everything but ropes, in the order the map lists them.
    pub fn objects(&self) -> impl Iterator<Item = &Object> {
        self.objects.iter().map(|placed| &placed.object)
    }

    pub fn ropes(&self) -> &[Rope] {
        &self.ropes
    }

    /// What to take along into the next room.
    pub fn into_ride(self) -> Ride {
        let mut objects = self.objects.into_iter();
        Ride {
            booster: objects
                .find(|placed| matches!(&placed.object, Object::Booster(it) if it.riding)),
            next: self.next,
            effects: self.effects,
        }
    }

    // Learning to dream dash

    /// Starts to wake up the room's first dream block, over about five seconds.
    /// It is only for show: the block stays solid to dashes until
    /// [`Traversal::learn_dream_dash`].
    pub fn wake_dream_block(&mut self) {
        if let Some(block) = self.dream_blocks_mut().next() {
            block.waking = Some(Waking {
                wait: 0.0,
                step: WakeStep::Start,
            });
        }
    }

    /// Whether a dream block is still waking up.
    pub fn is_waking(&self) -> bool {
        self.objects()
            .any(|object| matches!(object, Object::DreamBlock(it) if it.waking.is_some()))
    }

    /// Wakes up every dream block at once and lets the player dash through
    /// them. Record it in the session too, for the rooms to come. As in the
    /// original, blocks that move only start to when their room is next loaded.
    pub fn learn_dream_dash(&mut self) {
        self.dream_dash = true;
        for block in self.dream_blocks_mut() {
            block.wake();
            block.waking = None;
        }
    }

    fn dream_blocks_mut(&mut self) -> impl Iterator<Item = &mut DreamBlock> {
        self.objects
            .iter_mut()
            .filter_map(|placed| match &mut placed.object {
                Object::DreamBlock(block) => Some(block),
                _ => None,
            })
    }

    // Answers for the player's `World`

    pub(crate) fn platform_precedes_player(&self, id: PlatformId) -> bool {
        self.objects.iter().any(|placed| {
            placed.rank.0 < 0 && placed.object.platform() == Some(id)
        })
    }

    pub fn is_dream_block(&self, id: PlatformId) -> bool {
        self.dream_block(id).is_some()
    }

    /// `DreamBlock.SurfaceSoundIndex`: 12 once the player has the dream dash,
    /// 11 while the block is asleep.
    pub fn surface_sound_index(&self, id: PlatformId) -> Option<i32> {
        self.dream_block(id)
            .map(|block| if block.awake { 12 } else { 11 })
    }

    fn dream_block(&self, id: PlatformId) -> Option<&DreamBlock> {
        self.objects().find_map(|object| match object {
            Object::DreamBlock(block) if block.platform == id => Some(block),
            _ => None,
        })
    }

    /// For [`World::dream_block_in`].
    pub fn dream_block_in(&self, world: &solids::World, area: Rect) -> Option<PlatformId> {
        touching_solids(world, area).find(|id| self.dream_dash && self.is_dream_block(*id))
    }

    /// For [`World::solid_besides_dream_in`].
    pub fn solid_besides_dream_in(&self, world: &solids::World, area: Rect) -> bool {
        world.terrain().overlaps(to_solids(area))
            || touching_solids(world, area).any(|id| !self.is_dream_block(id))
    }

    pub(crate) fn set_scene_time(&mut self, clock: f32, delta: f32) {
        self.effects.clock = clock;
        self.set_delta(delta);
    }

    fn set_delta(&mut self, delta: f32) {
        self.effects.delta = delta;
    }

    pub(crate) fn take_draws(&mut self) -> u32 {
        std::mem::take(&mut self.effects.draws)
    }

    /// For [`World::left_dream_block`] and [`Effect::LeftDreamBlock`].
    pub fn left_dream_block(&mut self, world: &mut solids::World, id: PlatformId) {
        let Some(block) = self.dream_block(id) else {
            return;
        };
        let one_use = block.one_use;
        // DreamBlock.OnPlayerExit bursts dust even for reusable blocks.
        self.effects.draws += 16 * 9;
        if one_use {
            self.effects.list.push(Effect::FixturesShown {
                platform: id,
                shown: false,
            });
            self.remove(world, id);
        }
    }

    /// For [`World::dashed_into`]. `None` if the solid is not one of these
    /// objects or does not react to dashes.
    pub fn dashed_into(
        &mut self,
        world: &mut solids::World,
        id: PlatformId,
    ) -> Option<DashCollision> {
        self.objects
            .iter_mut()
            .find_map(|placed| match &mut placed.object {
                Object::DashBlock(block) if block.platform == id => {
                    Some(block.dashed(world, self.red_dash, &mut self.effects))
                }
                _ => None,
            })
    }

    /// The heart door removes its cover on entry or breaks it as it drops.
    pub(crate) fn uncover_door(
        &mut self,
        world: &mut solids::World,
        area: solids::Rect,
        smash: bool,
    ) -> Vec<Effect> {
        for placed in &mut self.objects {
            let Object::DashBlock(block) = &mut placed.object else {
                continue;
            };
            let Some(platform) = world.platform_mut(block.platform) else {
                continue;
            };
            if platform.rect != area || block.broken {
                continue;
            }
            if smash {
                block.smash(world, &mut self.effects);
            } else {
                platform.collidable = false;
                block.broken = true;
            }
            break;
        }
        self.take_effects()
    }

    /// Takes a dash block away for good without a sound or debris, for a
    /// skipped scene that would have broken it.
    pub fn drop_dash_block(&mut self, world: &mut solids::World, id: PlatformId) {
        for placed in &mut self.objects {
            if let Object::DashBlock(block) = &mut placed.object
                && block.platform == id
                && let Some(platform) = world.platform_mut(id)
            {
                platform.collidable = false;
                block.broken = true;
                self.effects.list.push(Effect::Gone(block.id.clone()));
            }
        }
    }

    /// The dash blocks that still stand.
    pub fn dash_blocks(&self) -> Vec<PlatformId> {
        let blocks = self.objects().filter_map(|object| match object {
            Object::DashBlock(block) if !block.broken => Some(block.platform),
            _ => None,
        });
        blocks.collect()
    }

    /// Breaks one of [`Traversal::dash_blocks`], into which something has run.
    pub fn break_dash_block(
        &mut self,
        world: &mut solids::World,
        id: PlatformId,
    ) -> Vec<Effect> {
        for placed in &mut self.objects {
            if let Object::DashBlock(block) = &mut placed.object
                && block.platform == id
            {
                block.smash(world, &mut self.effects);
            }
        }
        self.take_effects()
    }

    /// Breaks the first dash block that a circle touches, as a boss does who
    /// flies into it.
    pub fn smash_dash_block(
        &mut self,
        world: &mut solids::World,
        center: Vec2,
        radius: f32,
    ) -> Vec<Effect> {
        for placed in &mut self.objects {
            let Object::DashBlock(block) = &mut placed.object else {
                continue;
            };
            let platform = world.platform(block.platform);
            let touches = platform.is_some_and(|platform| {
                let rect = platform.rect;
                let x = center.x.clamp(rect.x as f32, rect.right() as f32);
                let y = center.y.clamp(rect.y as f32, rect.bottom() as f32);
                platform.collidable && vec2(center.x - x, center.y - y).length() < radius
            });
            if touches && !block.broken {
                block.smash(world, &mut self.effects);
                break;
            }
        }
        self.take_effects()
    }

    /// For [`World::booster_locked`].
    pub fn booster_locked(&self, id: BoosterId) -> bool {
        self.objects.iter().any(|placed| {
            placed.id == id.0
                && matches!(&placed.object, Object::Booster(it) if it.leaving_hub && it.riding)
        })
    }

    /// For [`World::booster_dashed`].
    pub fn booster_dashed(&mut self, id: BoosterId, direction: Vec2) {
        if let Some(booster) = find_booster(&mut self.objects, id) {
            booster.launch(direction, self.hub_locked, &mut self.effects);
        }
    }

    /// For [`World::booster_released`].
    pub fn booster_released(&mut self, id: BoosterId) {
        if let Some(booster) = find_booster(&mut self.objects, id) {
            booster.release(&mut self.effects);
        }
    }

    fn answer(&mut self, calls: Vec<Call>) {
        for call in calls {
            match call {
                Call::BoosterDashed(id, direction) => self.booster_dashed(id, direction),
                Call::BoosterReleased(id) => self.booster_released(id),
                Call::LeftDreamBlock(id) => self.effects.list.push(Effect::LeftDreamBlock(id)),
            }
        }
    }

    fn remove(&mut self, world: &mut solids::World, id: PlatformId) {
        world.remove(id);
        self.objects
            .retain(|placed| placed.object.platform() != Some(id));
    }

    // The tick

    /// Whether any dash block is there. Those that are left when their room
    /// goes hold the game still for [`SMASH_FREEZE`], as smashed ones do.
    pub fn has_dash_blocks(&self) -> bool {
        self.objects()
            .any(|object| matches!(object, Object::DashBlock(_)))
    }

    /// Takes away the blocks that broke in the last tick. Returns whether there
    /// were any, for the pause that makes a smash felt.
    pub fn clear_smashed(&mut self, world: &mut solids::World) -> bool {
        let broken: Vec<PlatformId> = self
            .objects()
            .filter_map(|object| match object {
                Object::DashBlock(block) if block.broken => Some(block.platform),
                _ => None,
            })
            .collect();
        for &id in &broken {
            self.remove(world, id);
        }
        !broken.is_empty()
    }

    /// Runs what comes before the player's update. `player` is `None` while
    /// they are dead or still on their way back to the spawn point.
    #[must_use]
    pub fn before_player(
        &mut self,
        world: &mut solids::World,
        player: Option<&mut Player>,
        input: &PlayerInput,
    ) -> Vec<Effect> {
        // Smashed blocks leave the room a tick late, and the pause that makes
        // a smash felt only starts then.
        if self.clear_smashed(world) {
            self.effects.list.push(Effect::Freeze(SMASH_FREEZE));
        }
        let state = player.as_ref().map(|player| player.state());
        self.red_dash = state == Some(State::RedDash);
        // In a dream dash, on the way up into a room and on the way back from a
        // death, the player is drawn in front of everything here, and so updates
        // last. After a landing the original puts them back at once, but no cloud
        // can tell: it throws them a tick after `SummitLand` ends.
        let depth = if matches!(
            state,
            Some(State::DreamDash | State::SummitLand | State::Respawn)
        ) {
            i32::MAX
        } else {
            0
        };
        // The list itself keeps the map's order, which pickups go by.
        let mut order: Vec<_> = self
            .objects
            .iter()
            .map(|placed| (placed.rank, placed.id))
            .collect();
        order.sort_unstable();
        let first = order.partition_point(|(rank, _)| rank.0 < depth);
        let ids = |part: &[((i32, u32), u32)]| part.iter().map(|(_, id)| *id).collect();
        self.rest = ids(&order[first..]);
        let order = ids(&order[..first]);
        self.run(world, player, input, order);
        self.take_effects()
    }

    /// Lets the player pick up feathers and enter boosters.
    #[must_use]
    pub fn touch(&mut self, world: &solids::World, player: &mut Player) -> Vec<Effect> {
        self.effects.follow(player);
        player.touch(|player| {
            for index in 0..self.objects.len() {
                let mut calls = Vec::new();
                let solids = &mut Solids {
                    world,
                    calls: &mut calls,
                };
                let Placed { id, object, .. } = &mut self.objects[index];
                match object {
                    Object::Booster(booster) => {
                        booster.touch(BoosterId(*id), solids, player, &mut self.effects);
                    }
                    Object::Feather(feather) => feather.touch(solids, player, &mut self.effects),
                    _ => {}
                }
                self.answer(calls);
            }
        });
        self.effects.follow(player);
        self.take_effects()
    }

    /// Runs what comes after the player's update. `player` is as for
    /// [`Traversal::before_player`].
    #[must_use]
    pub fn update(
        &mut self,
        world: &mut solids::World,
        player: Option<&mut Player>,
        input: &PlayerInput,
    ) -> Vec<Effect> {
        let mut player = player.filter(|player| player.state() != State::Dead);
        if player.is_none() {
            for event in self.effects.loops.clone() {
                self.effects.stop_loop(event);
            }
        }
        let rest = std::mem::take(&mut self.rest);
        self.run(world, player.as_deref_mut(), input, rest);
        if let Some(player) = player {
            self.effects.follow(player);
        }
        self.take_effects()
    }

    /// Updates these objects, or those of them that are still there.
    fn run(
        &mut self,
        world: &mut solids::World,
        mut player: Option<&mut Player>,
        input: &PlayerInput,
        ids: Vec<u32>,
    ) {
        for id in ids {
            let Some(index) = self.objects.iter().position(|placed| placed.id == id) else {
                continue;
            };
            // Someone may have died in the meantime.
            let player = player
                .as_deref_mut()
                .filter(|player| player.state() != State::Dead);
            let mut calls = Vec::new();
            let mut mover = Mover {
                world,
                player,
                input,
                effects: &mut self.effects,
                calls: &mut calls,
            };
            let Placed { rank, object, .. } = &mut self.objects[index];
            match object {
                Object::DreamBlock(block) => block.update(&mut mover),
                Object::Booster(booster) => {
                    booster.update(mover.player.as_deref(), self.caught, mover.effects);
                }
                Object::Feather(feather) => feather.update(mover.effects),
                Object::Cloud(cloud) => cloud.update(&mut mover),
                Object::DashBlock(_) => {}
                Object::BounceBlock(block) => {
                    let was_broken = matches!(block.state, BounceState::Broken { .. });
                    let returned = block.update(&mut mover, self.cold, &self.others);
                    // A broken block lies behind the player, so from its
                    // second tick on it updates before them.
                    if returned || (was_broken && rank.0 > 0) {
                        let depth = if returned { 9000 } else { -8990 };
                        *rank = (depth, self.next);
                        self.next += 1;
                    }
                }
            }
            self.answer(calls);
        }
    }

    fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects.list)
    }
}

/// A booster by its id. `None` if it stayed behind in another room.
fn find_booster(objects: &mut [Placed], id: BoosterId) -> Option<&mut Booster> {
    objects
        .iter_mut()
        .find_map(|placed| match &mut placed.object {
            Object::Booster(booster) if placed.id == id.0 => Some(booster),
            _ => None,
        })
}

/// The collidable solid platforms that overlap `area`, first to last.
fn touching_solids(world: &solids::World, area: Rect) -> impl Iterator<Item = PlatformId> {
    let area = to_solids(area);
    world
        .platforms()
        .iter()
        .filter(move |platform| {
            platform.kind == PlatformKind::Solid
                && platform.collidable
                && platform.rect.overlaps(area)
        })
        .map(|platform| platform.id)
}

/// Turns a point of the map file into a place in the world.
fn place(room: &Room, point: maps::Point) -> Vec2 {
    vec2(
        room.bounds.x as f32 + point.x,
        room.bounds.y as f32 + point.y,
    )
}

fn load_rope(room: &Room, entity: &maps::Entity) -> Option<Rope> {
    (entity.name == "wire").then(|| Rope {
        from: place(room, entity.position),
        to: place(room, entity.nodes[0]),
        above: entity.attributes.bool("above").unwrap_or(false),
    })
}

fn load_object(
    room: &Room,
    entity: &maps::Entity,
    setup: Setup,
    world: &mut solids::World,
    player: Option<Rect>,
) -> Option<Object> {
    let id = EntityId::new(&room.name, entity.id);
    if setup.gone.contains(&id) {
        return None;
    }
    let flag = |key: &str, default: bool| entity.attributes.bool(key).unwrap_or(default);
    let position = place(room, entity.position);
    let (x, y) = (position.x as i32, position.y as i32);
    let area = solids::Rect::new(x, y, entity.width, entity.height);
    Some(match entity.name.as_str() {
        "dreamBlock" => Object::DreamBlock(DreamBlock {
            seed: entity.id,
            platform: world.add_solid(area),
            one_use: flag("oneUse", false),
            below: flag("below", false),
            awake: setup.dream_dash,
            white: 0.0,
            white_height: 1.0,
            shaking: false,
            waking: None,
            wobble: 0.0,
            drift: entity
                .nodes
                .first()
                .filter(|_| setup.dream_dash)
                .map(|node| {
                    let to = place(room, *node);
                    let duration = minus(position, to).length() / 12.0;
                    let duration = if flag("fastMoving", false) {
                        duration / 3.0
                    } else {
                        duration
                    };
                    Drift {
                        from: position,
                        to,
                        duration,
                        left: duration,
                        back: false,
                    }
                }),
        }),
        "booster" => Object::Booster(Booster {
            position,
            red: flag("red", false),
            bubble: Bubble::Waiting,
            offset: Vec2::ZERO,
            hub: flag("ch9_hub_booster", false),
            leaving_hub: false,
            riding: false,
            red_dash: false,
            reuse_timer: 0.0,
            respawn_timer: 0.0,
        }),
        "infiniteStar" => Object::Feather(Feather {
            position,
            shielded: flag("shielded", false),
            single_use: flag("singleUse", false),
            present: true,
            respawn_timer: 0.0,
            glow: 1.0,
            sway: Wave::scattered(position.x, position.y),
        }),
        "cloud" => {
            let (inset, width) = if setup.side_chapter {
                (14, 26)
            } else {
                (16, 32)
            };
            let platform = world.add_one_way(x - inset, y, width);
            world.set_surface_sound(platform, 4);
            Object::Cloud(Cloud {
                platform,
                fragile: flag("fragile", false),
                small: setup.side_chapter,
                start_y: position.y,
                speed: 0.0,
                state: CloudState::Waiting,
            })
        }
        "dashBlock" => {
            // One that the player stands in goes on the next tick, like a smashed
            // one, and is in their way until then.
            let broken = player.is_some_and(|player| player.overlaps(to_player(area)));
            let tile = entity
                .attributes
                .text("tiletype")
                .and_then(|tile| tile.chars().next())
                .unwrap_or('3');
            let platform = world.add_solid(area);
            world.set_surface_sound(
                platform,
                crate::gameplay::footsteps::tile_sound_index(tile),
            );
            Object::DashBlock(DashBlock {
                platform,
                tile,
                blend_in: flag("blendin", false),
                permanent: flag("permanent", true),
                can_dash: flag("canDash", true),
                id,
                broken,
            })
        }
        "bounceBlock" => Object::BounceBlock(BounceBlock {
            platform: world.add_solid(area),
            ice: setup.cold,
            start: position,
            state: BounceState::Waiting,
            direction: Vec2::ZERO,
            speed: 0.0,
            reform_timer: 0.0,
        }),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dream_wobble_and_exit_draw_only_for_live_blocks() {
        let mut world = solids::World::default();
        let mut traversal = Traversal::default();
        let id = world.add_solid(solids::Rect::new(0, 0, 16, 16));
        traversal.add(Object::DreamBlock(DreamBlock {
            seed: 1,
            platform: id,
            one_use: true,
            below: false,
            awake: false,
            white: 0.0,
            white_height: 1.0,
            shaking: false,
            waking: None,
            wobble: 0.0,
            drift: None,
        }));
        traversal.set_delta(0.25);
        let input = PlayerInput::default();
        for turn in 0..4 {
            if turn == 1 {
                traversal.learn_dream_dash();
            }
            let _ = traversal.before_player(&mut world, None, &input);
            let _ = traversal.update(&mut world, None, &input);
            assert_eq!(traversal.take_draws(), u32::from(turn == 3));
        }
        traversal.left_dream_block(&mut world, id);
        assert_eq!(traversal.take_draws(), 16 * 9);
        traversal.left_dream_block(&mut world, id);
        assert_eq!(traversal.take_draws(), 0);
    }

    #[test]
    fn a_feathers_light_goes_out_and_comes_back_with_it() {
        let mut effects = Effects {
            delta: DELTA,
            ..Effects::default()
        };
        let mut feather = Feather {
            position: Vec2::ZERO,
            shielded: false,
            single_use: false,
            present: true,
            respawn_timer: 0.0,
            glow: 1.0,
            sway: Wave::default(),
        };
        feather.update(&mut effects);
        assert_eq!(feather.glow, 1.0);
        (feather.present, feather.respawn_timer) = (false, FEATHER_RESPAWN_TIME);
        let mut run = |ticks: usize| {
            (0..ticks).for_each(|_| feather.update(&mut effects));
            (feather.present, feather.glow)
        };
        // A quarter of a second each way.
        let (present, glow) = run(8);
        assert!(!present && glow > 0.4 && glow < 0.5, "{glow}");
        assert_eq!(run(8), (false, 0.0));
        let (present, glow) = run(170);
        assert!(present && glow > 0.0 && glow < 1.0, "{glow}");
        assert_eq!(run(15), (true, 1.0));
    }

    #[test]
    fn a_feather_sways_two_pixels_even_while_it_is_gone() {
        let mut effects = Effects {
            delta: DELTA,
            ..Effects::default()
        };
        let mut feather = Feather {
            position: Vec2::ZERO,
            shielded: false,
            single_use: false,
            present: false,
            respawn_timer: 0.0,
            glow: 1.0,
            sway: Wave::default(),
        };
        // A quarter, a half and three quarters of its 100 ticks.
        for sway in [2.0, 0.0, -2.0] {
            (0..25).for_each(|_| feather.update(&mut effects));
            assert!((feather.sway() - sway).abs() < 0.001, "{}", feather.sway());
        }
    }

    #[test]
    fn a_bubble_holds_on_for_the_tick_in_which_an_orb_catches_its_rider() {
        let mut booster = Booster {
            position: Vec2::ZERO,
            red: true,
            bubble: Bubble::Waiting,
            offset: Vec2::ZERO,
            hub: false,
            leaving_hub: false,
            riding: false,
            red_dash: false,
            reuse_timer: 0.0,
            respawn_timer: 0.0,
        };
        let mut effects = Effects {
            delta: DELTA,
            clock: 0.02,
            ..Effects::default()
        };
        booster.launch(vec2(0.0, -1.0), false, &mut effects);
        booster.update(None, true, &mut effects);
        assert_eq!((booster.bubble, effects.draws), (Bubble::Riding, 2 * BLOB_DRAWS));
        booster.update(None, false, &mut effects);
        assert_eq!((booster.bubble, effects.draws), (Bubble::Popped, 2 * BLOB_DRAWS));
    }

    #[test]
    fn a_dropped_dash_block_makes_no_sound_but_still_pauses_the_game() {
        let mut world = solids::World::default();
        let mut traversal = Traversal::default();
        let platform = world.add_solid(solids::Rect::new(0, 0, 16, 16));
        let id = EntityId::new("a", 1);
        traversal.add(Object::DashBlock(DashBlock {
            platform,
            tile: '1',
            blend_in: false,
            permanent: false,
            can_dash: true,
            id: id.clone(),
            broken: false,
        }));
        assert!(traversal.has_dash_blocks());
        traversal.drop_dash_block(&mut world, platform);
        assert!(!world.platform(platform).unwrap().collidable);
        let effects = traversal.before_player(&mut world, None, &PlayerInput::default());
        assert_eq!(effects, [Effect::Gone(id), Effect::Freeze(SMASH_FREEZE)]);
        assert!(!traversal.has_dash_blocks() && world.platform(platform).is_none());
    }
}
