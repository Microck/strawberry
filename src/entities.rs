//! Room entities that act on the player: strawberries, springs, dash refills,
//! spikes, falling blocks and checkpoints.
//!
//! [`Entities`] owns one room's worth. It never touches the player or the save
//! file. It reads a [`Visitor`], and answers with [`Effect`]s for the caller to
//! apply in order. Each tick, unless the game is frozen:
//!
//! 1. apply the effects of [`Entities::before_player`], then update the player;
//! 2. call [`Entities::touch`] and apply its effects;
//! 3. build a new [`Visitor`], because step 2 may have moved the player;
//! 4. call [`Entities::update`] and apply its effects.
//!
//! Platforms live in the shared [`World`]. Falling blocks add themselves to it.
//! Spikes and springs follow whichever platform they are fixed to, and go away
//! with it. Add every platform that can hold them, then call
//! [`Entities::attach`].
//!
//! Positions are world pixels, with y pointing down.

use crate::motion::Tour;
use crate::maps::{self, Point, Room};
use crate::movers::{Making, pass_over};
use crate::runtime::{Random, calc};
use crate::save::{EntityId, SaveData, Session};
use crate::solids::{Axis, Grip, PlatformId, PlatformKind, Rect, Surface, World};
use crate::weather::Wave;

/// Seconds per tick. See `runtime::DELTA`.
const DELTA: f32 = 0.016_666_7;

/// Every map entity name that [`Entities::load`] understands.
pub const HANDLED: [&str; 14] = [
    "strawberry",
    "goldenBerry",
    // Despite its name, the winged golden berry of the first chapter.
    "memorialTextController",
    "spring",
    "wallSpringLeft",
    "wallSpringRight",
    "refill",
    "spikesUp",
    "spikesDown",
    "spikesLeft",
    "spikesRight",
    "fallingBlock",
    "checkpoint",
    "summitcheckpoint",
];

const REFILL_RESPAWN_TIME: f32 = 2.5;
const REFILL_FREEZE: f32 = 0.05;
const SUPER_BOUNCE_SPEED: f32 = -185.0;
const SIDE_BOUNCE_SPEED: (f32, f32) = (240.0, -140.0);
/// The pictures of a spring's bounce, and how long each stays. The first is also
/// the spring at rest.
const SPRING_FRAMES: [u32; 14] = [0, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 3, 4, 5];
const SPRING_FRAME_TIME: f32 = 0.07;
const SPRING_WOBBLE_TIME: f32 = 1.0;
const WOBBLES_PER_SECOND: f32 = 4.0;
const TIRED_STAMINA: f32 = 20.0;
const MAX_STAMINA: f32 = 110.0;

const FALL_ACCEL: f32 = 500.0;
const FALL_MAX: f32 = 160.0;
const FALL_SHAKE_TIME: f32 = 0.2;
/// How much longer a block hangs while the player stays on it.
const FALL_HOLD_TIME: f32 = 0.4;

const BERRY_FOLLOW_DELAY: f32 = 0.3;
const BERRY_COLLECT_TIME: f32 = 0.15;
const COMBO_TIME: f32 = 2.5;
const SEED_FOLLOW_DELAY: f32 = 0.2;
const SEED_KEEP_TIME: f32 = 0.25;
const SEED_GRACE_TIME: f32 = 0.15;
const SEED_WOBBLE_TIME: f32 = 0.5;
/// How long gathered seeds circle, and then how long they take to meet.
const SEED_SPIN_TIME: f32 = 4.0;
const SEED_MEET_TIME: f32 = 0.6;
const SEED_SPIN_RADIUS: f32 = 25.0;
/// How far around they go, in radians.
const SEED_SPIN_TURNS: f32 = 32.201_324;
/// How long the camera takes to reach the berry, and its speed on the way back.
const SEED_PAN_TIME: f32 = 3.5;
const SEED_PAN_SPEED: f32 = 180.0;
/// After a longer way back than this, the scene waits a moment.
const SEED_PAN_FAR: f32 = 80.0;
const VIEW: (i32, i32) = (320, 180);

const TRAIL_LENGTH: usize = 350;
const TRAIL_SPACING: f32 = 3.0;
/// Trail points between two followers.
const FOLLOWER_GAP: usize = 5;

const fn point(x: f32, y: f32) -> Point {
    Point { x, y }
}

fn distance(a: Point, b: Point) -> f32 {
    (a.x - b.x).hypot(a.y - b.y)
}

fn approach(value: f32, target: f32, step: f32) -> f32 {
    if value > target {
        (value - step).max(target)
    } else {
        (value + step).min(target)
    }
}

/// A box of this size centred on a point that may lie between pixels.
fn centred_box_overlaps(centre: Point, size: f32, rect: Rect) -> bool {
    let half = size / 2.0;
    centre.x - half < rect.right() as f32
        && centre.x + half > rect.x as f32
        && centre.y - half < rect.bottom() as f32
        && centre.y + half > rect.y as f32
}

/// What the entities need to know about a living player.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Visitor {
    /// Collides with platforms.
    pub hitbox: Rect,
    /// Collides with entities. Two pixels shorter, at the feet.
    pub hurtbox: Rect,
    pub speed: (f32, f32),
    /// How the player holds on to solids. `Inside` means a dream dash, during
    /// which springs do nothing.
    pub grip: Grip,
    pub on_ground: bool,
    /// Whether that ground is safe to collect berries on. Falling blocks are
    /// accounted for here, so the caller need not know about them.
    pub on_safe_ground: bool,
    /// Flying up into a room, which the player does in front of everything and
    /// so after everything: the berries only know the ground of a tick ago.
    pub flies_in: bool,
    /// Started a dash this tick, which scares winged berries away.
    pub dashed: bool,
    pub dashes: i32,
    pub max_dashes: i32,
    pub stamina: f32,
}

impl Visitor {
    fn feet(&self) -> Point {
        point(
            self.hitbox.x as f32 + self.hitbox.width as f32 / 2.0,
            self.hitbox.bottom() as f32,
        )
    }

    fn rides(&self, solid: Rect) -> bool {
        let (x, y) = match self.grip {
            Grip::Feet => (0, 1),
            Grip::Side(side) => (side, 0),
            Grip::Inside => (0, 0),
            Grip::Nothing => return false,
        };
        self.hitbox.offset(x, y).overlaps(solid)
    }

    fn shift(&mut self, x: i32, y: i32) {
        self.hitbox = self.hitbox.offset(x, y);
        self.hurtbox = self.hurtbox.offset(x, y);
    }

    /// What every spring does besides changing speed.
    fn bounced(&mut self, speed: (f32, f32)) {
        self.speed = speed;
        self.dashes = self.dashes.max(self.max_dashes);
        self.stamina = MAX_STAMINA;
        self.grip = Grip::Feet;
    }
}

/// Something for the rest of the game to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Kill the player, knocking the body this way.
    Kill { direction: (f32, f32) },
    /// `Player::super_bounce`.
    SuperBounce { from_y: f32 },
    /// `Player::side_bounce`. `direction` is -1 for left and 1 for right.
    SideBounce { direction: i32, from: Point },
    /// The player bounced on a spring fixed to `platform`, which belongs to
    /// another module. Tell that module, because the original's move blocks
    /// start to move and its floating blocks give way. `direction` is the way
    /// the spring throws. For holdables, see [`Entities::spring_bounced`].
    SpringBounced {
        platform: PlatformId,
        direction: Direction,
    },
    /// `Player::use_refill`.
    Refill { two_dashes: bool },
    /// Pause the game for this many seconds.
    Freeze(f32),
    /// Shake the screen, along `direction` or, when that is zero, at random.
    Shake { direction: (f32, f32), seconds: f32 },
    Sound {
        event: &'static str,
        position: Point,
        parameters: Vec<(&'static str, f32)>,
    },
    /// A solid moved, and the world already has it at `to`. Call
    /// `Player::solid_moved` to carry or push the player. `lift_speed` is in
    /// pixels per second.
    ///
    /// `from` and `to` are equal when a landing only passes on its speed.
    BlockMoved {
        id: PlatformId,
        from: Rect,
        to: Rect,
        lift_speed: (f32, f32),
    },
    /// The player picked up a berry. If it is golden, call
    /// `SaveData::grab_golden_strawberry`.
    StrawberryTouched { id: EntityId, golden: bool },
    /// Call `SaveData::collect_strawberry`. `combo` counts berries collected in
    /// quick succession, from 0.
    StrawberryCollected {
        id: EntityId,
        position: Point,
        golden: bool,
        moon: bool,
        ghost: bool,
        combo: u32,
    },
    /// The berry's last seed was picked up. The berry appears by itself.
    SeedsGathered { id: EntityId },
    /// Set this session flag.
    SetFlag(String),
    /// Call `SaveData::reach_checkpoint`, and save the file if it is new.
    CheckpointReached,
    /// Call `Session::raise_summit_flag`.
    SummitFlagRaised {
        number: i32,
        respawn: Point,
        landed: bool,
    },
}

/// Effects in the order they happened.
#[derive(Default)]
struct Effects(Vec<Effect>);

impl Effects {
    fn push(&mut self, effect: Effect) {
        self.0.push(effect);
    }

    fn sound(&mut self, event: &'static str, position: Point) {
        self.sound_with(event, position, Vec::new());
    }

    fn sound_with(
        &mut self,
        event: &'static str,
        position: Point,
        parameters: Vec<(&'static str, f32)>,
    ) {
        self.push(Effect::Sound {
            event,
            position,
            parameters,
        });
    }
}

/// Which way spikes point, or a spring throws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    const fn vector(self) -> (i32, i32) {
        match self {
            Direction::Up => (0, -1),
            Direction::Down => (0, 1),
            Direction::Left => (-1, 0),
            Direction::Right => (1, 0),
        }
    }
}

/// How spikes look. Chance decides, but none of it matters to the game.
#[derive(Clone, Debug, PartialEq)]
pub enum SpikeArt {
    Tiles {
        /// The art's name in `danger/spikes/`.
        style: String,
        /// For each tile along the row, how far into the list of images its own
        /// is, from 0 to 1.
        picks: Vec<f64>,
    },
    Tentacles(Vec<Tentacle>),
}

/// Two tiles of moving spikes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tentacle {
    /// Pixels from the start of the row to its middle.
    pub along: f32,
    /// Which of [`TENTACLE_CLIPS`] it plays.
    pub clip: usize,
    /// The frame that it starts from.
    pub frame: usize,
    pub flipped: bool,
}

/// First image and length of each clip of `danger/tentacles`.
pub const TENTACLE_CLIPS: [(usize, usize); 3] = [(0, 6), (6, 5), (11, 6)];

impl SpikeArt {
    /// The spikes of a map that names no style of its own.
    fn area_style(area: usize) -> &'static str {
        match area {
            4 => "cliffside",
            6 => "reflection",
            7 => "outline",
            _ => "default",
        }
    }

    /// Takes the numbers that the original does as spikes join their room.
    fn pick(&mut self, size: i32, random: &mut Random) {
        match self {
            SpikeArt::Tiles { picks, .. } => {
                *picks = (0..size / 8).map(|_| random.next_f64()).collect();
            }
            SpikeArt::Tentacles(tentacles) => {
                let whole = size / 16;
                let half = (size / 8 % 2 == 1).then_some(whole as f32 - 0.5);
                let places = (0..whole).map(|index| index as f32).chain(half);
                *tentacles = places
                    .map(|place| {
                        let clip = random.below(3);
                        let frames = TENTACLE_CLIPS[clip].1;
                        // The timer and the frame that it plays from, which the
                        // last number replaces.
                        random.next();
                        random.next();
                        let flipped = random.below(2) == 0;
                        Tentacle {
                            along: (place + 0.5) * 16.0,
                            clip,
                            frame: random.below(frames),
                            flipped,
                        }
                    })
                    .collect();
            }
        }
    }
}

/// What makes a [`Fixture`] different from others.
#[derive(Clone, Debug, PartialEq)]
pub enum FixtureKind {
    Spikes { art: SpikeArt },
    Spring {
        /// A few springs only work on things the player throws.
        player_can_use: bool,
    },
}

/// Spikes or a spring, which stick to a platform when they are next to one.
#[derive(Clone, Debug)]
pub struct Fixture {
    pub kind: FixtureKind,
    pub direction: Direction,
    pub rect: Rect,
    /// While this is false it touches nothing and must not be drawn. See
    /// [`Entities::show_fixtures`].
    pub shown: bool,
    /// The platform it is fixed to, and its offset from that. Fixtures on
    /// terrain have none, because terrain does not move.
    platform: Option<(PlatformId, i32, i32)>,
    recoil: Recoil,
}

/// How a spring looks after it threw something. Spikes never use theirs.
#[derive(Clone, Copy, Debug, Default)]
struct Recoil {
    /// The place in [`SPRING_FRAMES`], and the time spent there. `None` at rest.
    frame: Option<(usize, f32)>,
    /// Seconds since the bounce, until the wobble has died down. It outlasts
    /// the frames.
    wobble: Option<f32>,
}

impl Recoil {
    fn start() -> Recoil {
        Recoil {
            frame: Some((0, 0.0)),
            wobble: Some(0.0),
        }
    }

    fn update(&mut self) {
        if let Some((frame, time)) = &mut self.frame {
            *time += DELTA;
            if *time >= SPRING_FRAME_TIME {
                *time -= SPRING_FRAME_TIME;
                *frame += 1;
            }
            if *frame == SPRING_FRAMES.len() {
                self.frame = None;
            }
        }
        self.wobble = self
            .wobble
            .map(|time| time + DELTA)
            .filter(|time| *time < SPRING_WOBBLE_TIME);
    }
}

impl Fixture {
    /// Which picture of `objects/spring/` to draw, from 0 to 5. 0 is at rest.
    pub fn spring_frame(&self) -> u32 {
        self.recoil
            .frame
            .map_or(0, |(frame, _)| SPRING_FRAMES[frame])
    }

    /// How far to stretch a spring's picture away from its base, before turning
    /// it. 1 is at rest.
    pub fn spring_stretch(&self) -> f32 {
        self.recoil
            .wobble
            .map_or(1.0, |time| 1.0 + 0.2 * wobble(time, SPRING_WOBBLE_TIME))
    }

    /// Whether it is a spring that can throw things now.
    fn is_ready_spring(&self) -> bool {
        self.shown && matches!(self.kind, FixtureKind::Spring { .. })
    }

    /// What a spring does whenever it throws something, apart from the sound.
    /// Returns the platform it is fixed to, unless that is one of `blocks`.
    fn recoil(&mut self, blocks: &mut [FallingBlock]) -> Option<PlatformId> {
        self.recoil = Recoil::start();
        let (id, ..) = self.platform?;
        match blocks.iter_mut().find(|block| block.id == id) {
            Some(block) => {
                block.triggered = true;
                None
            }
            None => Some(id),
        }
    }

    /// Fixes it to the first platform behind it.
    fn attach(&mut self, world: &World) {
        let (x, y) = self.direction.vector();
        let behind = self.rect.offset(-x, -y);
        let spikes = matches!(self.kind, FixtureKind::Spikes { .. });
        let platform = world.platforms().iter().find(|platform| {
            platform.rect.overlaps(behind)
                && match platform.kind {
                    PlatformKind::Solid => !spikes || !platform.rect.overlaps(self.rect),
                    PlatformKind::OneWay => !spikes || self.direction == Direction::Up,
                }
        });
        self.platform = platform.map(|platform| {
            let (x, y) = (self.rect.x - platform.rect.x, self.rect.y - platform.rect.y);
            (platform.id, x, y)
        });
    }

    /// Catches up with its platform. Returns false if that is gone.
    fn follow(&mut self, world: &World) -> bool {
        let Some((id, x, y)) = self.platform else {
            return true;
        };
        let platform = world.platform(id);
        if let Some(platform) = platform {
            (self.rect.x, self.rect.y) = (platform.rect.x + x, platform.rect.y + y);
        }
        platform.is_some()
    }

    fn touch(&mut self, visitor: &mut Visitor, blocks: &mut [FallingBlock], effects: &mut Effects) {
        match self.kind {
            FixtureKind::Spikes { .. } => {
                if self.pierces(visitor) {
                    let (x, y) = self.direction.vector();
                    effects.push(Effect::Kill {
                        direction: (x as f32, y as f32),
                    });
                }
            }
            FixtureKind::Spring { player_can_use } => {
                if player_can_use && visitor.grip != Grip::Inside && self.bounce(visitor, effects) {
                    effects.sound(
                        "event:/game/general/spring",
                        point(
                            self.rect.x as f32 + self.rect.width as f32 / 2.0,
                            self.rect.bottom() as f32,
                        ),
                    );
                    if let Some(platform) = self.recoil(blocks) {
                        effects.push(Effect::SpringBounced {
                            platform,
                            direction: self.direction,
                        });
                    }
                }
            }
        }
    }

    /// Spikes only hurt a player who is not moving away from them.
    fn pierces(&self, visitor: &Visitor) -> bool {
        let (x, y) = visitor.speed;
        match self.direction {
            Direction::Up => y >= 0.0 && visitor.hurtbox.bottom() <= self.rect.bottom(),
            Direction::Down => y <= 0.0,
            Direction::Left => x >= 0.0,
            Direction::Right => x <= 0.0,
        }
    }

    /// Throws the visitor. `visitor` gets the same change that the effect will
    /// make to the player, so that later fixtures see it.
    fn bounce(&self, visitor: &mut Visitor, effects: &mut Effects) -> bool {
        if self.direction == Direction::Up {
            if visitor.speed.1 < 0.0 {
                return false;
            }
            visitor.shift(0, self.rect.y - visitor.hitbox.bottom());
            visitor.bounced((0.0, SUPER_BOUNCE_SPEED));
            effects.push(Effect::SuperBounce {
                from_y: self.rect.y as f32,
            });
            return true;
        }

        let direction = self.direction.vector().0;
        let (speed, rise) = SIDE_BOUNCE_SPEED;
        let speed = speed * direction as f32;
        if visitor.speed.0.abs() > speed.abs() && visitor.speed.0 * speed > 0.0 {
            return false;
        }
        let middle = self.rect.y + self.rect.height / 2;
        let (edge, x) = if direction > 0 {
            (self.rect.right(), self.rect.right() - visitor.hitbox.x)
        } else {
            (self.rect.x, self.rect.x - visitor.hitbox.right())
        };
        visitor.shift(x, (middle - visitor.hitbox.bottom()).clamp(-4, 4));
        visitor.bounced((speed, rise));
        effects.push(Effect::SideBounce {
            direction,
            from: point(edge as f32, middle as f32),
        });
        true
    }
}

/// A crystal that gives back dashes and stamina.
#[derive(Clone, Debug)]
pub struct Refill {
    pub position: Point,
    pub two_dashes: bool,
    pub one_use: bool,
    /// Seconds until it is back, or 0 while it is there.
    pub respawn_timer: f32,
    /// Opacity of its light. It has no say in anything but the picture.
    pub glow: f32,
    /// Moves its image and bloom, but not its light. Only for the picture too.
    sway: Wave,
    updated_before_player: bool,
}

/// How often refills and feathers sway up and down in a second.
pub(crate) const SWAY_FREQUENCY: f32 = 0.6;
/// How far they do, in pixels.
pub(crate) const SWAY_HEIGHT: f32 = 2.0;

impl Refill {
    /// How far below `position` its image and bloom are.
    pub(crate) fn sway(&self) -> f32 {
        self.sway.value * SWAY_HEIGHT
    }

    pub(crate) fn can_glow(&self) -> bool {
        self.respawn_timer == 0.0 && !self.updated_before_player
    }

    fn touch(&mut self, visitor: &mut Visitor, effects: &mut Effects) {
        let dashes = if self.two_dashes {
            2
        } else {
            visitor.max_dashes
        };
        let needed = visitor.dashes < dashes || visitor.stamina < TIRED_STAMINA;
        if self.respawn_timer > 0.0 || !needed {
            return;
        }
        (visitor.dashes, visitor.stamina) = (dashes, MAX_STAMINA);
        self.respawn_timer = REFILL_RESPAWN_TIME;
        effects.push(Effect::Refill {
            two_dashes: self.two_dashes,
        });
        let sound = if self.two_dashes {
            "event:/new_content/game/10_farewell/pinkdiamond_touch"
        } else {
            "event:/game/general/diamond_touch"
        };
        effects.sound(sound, self.position);
    }

    fn update(&mut self, effects: &mut Effects) {
        self.advance(effects);
        self.sway.update(SWAY_FREQUENCY, DELTA);
        let shown = f32::from(u8::from(self.respawn_timer <= 0.0));
        self.glow = crate::runtime::calc::approach(self.glow, shown, 4.0 * DELTA);
    }

    fn advance(&mut self, effects: &mut Effects) {
        if self.respawn_timer <= 0.0 {
            return;
        }
        // The crystal starts its coroutine on its own first turn after contact.
        if self.respawn_timer == REFILL_RESPAWN_TIME {
            effects.push(Effect::Freeze(REFILL_FREEZE));
            effects.push(Effect::Shake {
                direction: (0.0, 0.0),
                seconds: 0.3,
            });
        }
        self.respawn_timer -= DELTA;
        if self.respawn_timer <= 0.0 {
            self.respawn_timer = 0.0;
            let sound = if self.two_dashes {
                "event:/new_content/game/10_farewell/pinkdiamond_return"
            } else {
                "event:/game/general/diamond_return"
            };
            effects.sound(sound, self.position);
        }
    }
}

/// Something in the player's way. Map order decides which one acts first.
#[derive(Clone, Debug)]
pub enum Object {
    Fixture(Fixture),
    Refill(Refill),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Fall {
    Waiting,
    /// Shaking, and held up a little longer by the player.
    Hanging {
        left: f32,
    },
    Falling {
        speed: f32,
    },
    Landed,
    /// On something that may move away.
    Resting,
    /// On terrain, for good.
    Settled,
    /// Below the room.
    Lost,
}

/// A solid that drops after the player touches it.
#[derive(Clone, Debug)]
pub struct FallingBlock {
    pub id: PlatformId,
    /// Its number in the map.
    entity: i32,
    /// Tileset, as in the room's terrain.
    pub tile: char,
    /// Drawn behind everything else.
    pub behind: bool,
    /// Whether to draw it jittering.
    pub shaking: bool,
    /// Whether climbing its sides sets it off too.
    climb_fall: bool,
    triggered: bool,
    fall: Fall,
    dust_draws: u32,
    /// Seconds before `fall` goes on.
    wait: f32,
}

impl FallingBlock {
    /// Whether the player could collect berries while standing on it.
    fn is_safe(&self) -> bool {
        self.fall == Fall::Settled
    }

    fn holds_player(&self, rect: Rect, visitor: Option<&Visitor>) -> bool {
        visitor.is_some_and(|visitor| {
            if self.climb_fall {
                visitor.rides(rect)
            } else {
                visitor.hitbox.overlaps(rect.offset(0, -1))
            }
        })
    }

    /// Whether the player is close enough to keep it hanging.
    fn is_held(&self, rect: Rect, visitor: Option<&Visitor>) -> bool {
        let beside = |visitor: &Visitor| {
            [-1, 1]
                .into_iter()
                .any(|x| visitor.hitbox.overlaps(rect.offset(x, 0)))
        };
        self.triggered
            || self.holds_player(rect, visitor)
            || (self.climb_fall && visitor.is_some_and(beside))
    }

    /// Both sounds of a block with this tile: shaking and landing.
    fn sounds(&self) -> [&'static str; 2] {
        match self.tile {
            '3' => [
                "event:/game/01_forsaken_city/fallblock_ice_shake",
                "event:/game/01_forsaken_city/fallblock_ice_impact",
            ],
            '9' => [
                "event:/game/03_resort/fallblock_wood_shake",
                "event:/game/03_resort/fallblock_wood_impact",
            ],
            'g' => [
                "event:/game/06_reflection/fallblock_boss_shake",
                "event:/game/06_reflection/fallblock_boss_impact",
            ],
            _ => [
                "event:/game/general/fallblock_shake",
                "event:/game/general/fallblock_impact",
            ],
        }
    }

    fn start_shaking(&mut self, rect: Rect, effects: &mut Effects) {
        self.shaking = true;
        self.wait = FALL_SHAKE_TIME;
        self.fall = Fall::Hanging {
            left: FALL_HOLD_TIME,
        };
        let centre = point(
            rect.x as f32 + rect.width as f32 / 2.0,
            rect.y as f32 + rect.height as f32 / 2.0,
        );
        effects.sound(self.sounds()[0], centre);
    }

    /// Whether another platform of either kind is right below.
    fn is_supported(&self, world: &mut World, rect: Rect, one_ways: bool) -> bool {
        let below = rect.offset(0, 1);
        // It must not count itself.
        let collidable = self.set_collidable(world, false);
        let supported = world.solid_at(below).is_some()
            || (one_ways && world.one_ways_at(below).next().is_some());
        self.set_collidable(world, collidable);
        supported
    }

    /// Returns the previous setting.
    fn set_collidable(&self, world: &mut World, on: bool) -> bool {
        world
            .platform_mut(self.id)
            .is_some_and(|platform| std::mem::replace(&mut platform.collidable, on))
    }

    /// Runs one tick. Returns false once the block is gone.
    fn update(
        &mut self,
        world: &mut World,
        room: Rect,
        visitor: Option<&Visitor>,
        effects: &mut Effects,
    ) -> bool {
        let Some(platform) = world.platform_mut(self.id) else {
            return false;
        };
        platform.lift_speed = [0.0; 2];
        let rect = platform.rect;
        self.dust_draws = 0;
        // The tick that uses up the wait does nothing else, as in the original.
        if self.wait > 0.0 {
            self.wait -= DELTA;
            return true;
        }

        if let Fall::Hanging { left } = &mut self.fall {
            let time_left = *left > 0.0;
            *left -= DELTA;
            if time_left && self.is_held(rect, visitor) {
                return true;
            }
            self.shaking = false;
            // FallingBlock.Sequence always emits two P_FallDustB. Only a
            // solid above the sample also releases two textured P_FallDustA.
            for x in (2..rect.width).step_by(4) {
                self.dust_draws += 2 * 6;
                if world.solid_at(Rect::new(rect.x + x, rect.y - 2, 1, 1)).is_some() {
                    self.dust_draws += 2 * 9;
                }
            }
            // It starts to fall in the same tick.
            self.fall = Fall::Falling { speed: 0.0 };
        }
        if self.fall == Fall::Landed {
            self.shaking = false;
            self.fall = if world.terrain().overlaps(rect.offset(0, 1)) {
                Fall::Settled
            } else {
                Fall::Resting
            };
        }

        match self.fall {
            Fall::Waiting => {
                if self.triggered || self.holds_player(rect, visitor) {
                    self.start_shaking(rect, effects);
                }
            }
            Fall::Resting => {
                if self.is_supported(world, rect, true) {
                    self.wait = 0.1;
                } else {
                    self.start_shaking(rect, effects);
                }
            }
            Fall::Falling { speed } => {
                let speed = approach(speed, FALL_MAX, FALL_ACCEL * DELTA);
                self.fall = Fall::Falling { speed };
                self.drop(world, room, rect, speed, effects);
            }
            Fall::Lost => {
                world.remove(self.id);
                return false;
            }
            Fall::Hanging { .. } | Fall::Landed | Fall::Settled => {}
        }
        true
    }

    fn drop(
        &mut self,
        world: &mut World,
        room: Rect,
        from: Rect,
        speed: f32,
        effects: &mut Effects,
    ) {
        // The player is not one of the world's actors. They move when the
        // caller applies `BlockMoved`, so nothing here can be crushed.
        let (_, hit) =
            world.move_platform_until_blocked(self.id, Axis::Y, speed * DELTA, speed, &mut []);
        let to = world
            .platform(self.id)
            .map_or(from, |platform| platform.rect);
        if to != from || hit.is_some() {
            effects.push(Effect::BlockMoved {
                id: self.id,
                from,
                to,
                lift_speed: (0.0, speed),
            });
        }
        if hit.is_some() {
            // LandParticles samples the support under each four-pixel column.
            for x in (2..=to.width).step_by(4) {
                if world.solid_at(Rect::new(to.x + x, to.bottom() + 3, 1, 1)).is_some() {
                    self.dust_draws += 2 * 9;
                }
            }
            self.fall = Fall::Landed;
            self.wait = FALL_SHAKE_TIME;
            self.shaking = true;
            let bottom = point(to.x as f32 + to.width as f32 / 2.0, to.bottom() as f32);
            effects.sound(self.sounds()[1], bottom);
            effects.push(Effect::Shake {
                direction: (0.0, 1.0),
                seconds: 0.3,
            });
        } else if to.y > room.bottom() + 16
            || (to.y > room.bottom() - 1 && self.is_supported(world, to, false))
        {
            self.set_collidable(world, false);
            self.fall = Fall::Lost;
            self.wait = 0.2;
        }
    }
}

/// Marks the room as a place to restart from as soon as the player is in it.
#[derive(Clone, Debug)]
pub struct Checkpoint {
    pub position: Point,
    /// Where a run that starts here begins. Use the nearest spawn point.
    pub start: Point,
    /// Names the art. Empty means the chapter's own.
    pub background: String,
    pub lit: bool,
    triggered: bool,
    /// Seconds since it was lit. This only shows.
    shown: f32,
    /// Whether it was lit in an earlier visit, and so stays calm.
    is_old: bool,
}

impl Checkpoint {
    /// How long each picture of its light shows.
    const PICTURE: f32 = 0.05;
    /// The last picture of the light turning on, which then stays.
    const ON: usize = 9;

    /// Which picture of the light shows, and how bright it is. Once on, it
    /// settles at half its brightness and breathes.
    pub fn highlight(&self) -> (usize, f32) {
        if !self.lit {
            return (0, 1.0);
        }
        let turns_on = Self::PICTURE * (Self::ON + 1) as f32;
        let on = self.shown - if self.is_old { 0.0 } else { turns_on };
        if on < 0.0 {
            return ((self.shown / Self::PICTURE) as usize, 1.0);
        }
        let breath = (1.0 + (std::f32::consts::FRAC_PI_2 + on * 2.0).sin()) / 2.0;
        let fade = if self.is_old { 0.5 } else { (1.0 - on).max(0.5) };
        (Self::ON, (0.5 + breath * 0.5) * fade)
    }

    /// Which picture of the flash over it shows. It rests long between two.
    pub fn flash(&self) -> Option<usize> {
        const REST: usize = 7;
        const BEFORE: usize = 10;
        const ALL: usize = BEFORE + REST + 1 + 60;
        let at = (self.shown / Self::PICTURE) as usize % ALL;
        self.lit.then(|| match at.checked_sub(BEFORE) {
            Some(picture) => picture.min(REST),
            None => REST,
        })
    }

    /// How far its light has come on, from 0 to 1 in two seconds.
    fn coming_on(&self) -> f32 {
        if self.is_old { 1.0 } else { (self.shown * 0.5).min(1.0) }
    }

    /// How bright its light is. It overshoots as it comes on.
    pub fn glow(&self) -> f32 {
        crate::runtime::ease::big_back_out(self.coming_on())
    }

    /// How far its light swells up on the way, from 0 to 1 and back.
    pub fn swell(&self) -> f32 {
        calc::yo_yo(self.coming_on())
    }
}

/// A numbered flag of the climb to the summit. Touching it moves the respawn.
#[derive(Clone, Debug)]
pub struct SummitFlag {
    pub position: Point,
    pub number: i32,
    pub respawn: Point,
    pub raised: bool,
    /// Has not been through its first update, which tells spawning on it from
    /// landing on it.
    fresh: bool,
}

impl SummitFlag {
    fn update(&mut self, visitor: &Visitor, effects: &mut Effects) {
        let landed = !std::mem::take(&mut self.fresh);
        let area = Rect::new(
            self.position.x as i32 - 16,
            self.position.y as i32 - 8,
            32,
            32,
        );
        let settled = visitor.on_ground && visitor.speed.1 >= 0.0;
        if self.raised || !area.overlaps(visitor.hitbox) || (landed && !settled) {
            return;
        }
        self.raised = true;
        effects.push(Effect::SummitFlagRaised {
            number: self.number,
            respawn: self.respawn,
            landed,
        });
        if landed {
            effects.sound("event:/game/07_summit/checkpoint_confetti", self.position);
        }
    }
}

/// Swings between -1 and 1, ever less until `length` seconds have passed.
fn wobble(time: f32, length: f32) -> f32 {
    (std::f32::consts::TAU * WOBBLES_PER_SECOND * time).cos() * (1.0 - time / length)
}

/// A detached berry stays at the target, independent of the leader, until touched.
#[derive(Clone, Debug)]
struct Detachment {
    from: Point,
    target: Point,
    progress: f32,
    step: f32,
    global: bool,
}

impl Detachment {
    fn advance(&mut self, position: &mut Point) {
        self.progress = (self.progress + self.step).min(1.0);
        let t = cube_in_out(self.progress);
        *position = between(self.from, self.target, t);
        position.y -= 128.0 * t * (1.0 - t);
    }
}

/// How a berry or a seed is moving.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Motion {
    /// At home.
    Resting,
    /// Trailing the player, once `delay` seconds are over.
    Following { delay: f32 },
    /// On its way back home.
    Returning { from: Point, elapsed: f32 },
}

/// One piece of a berry that has to be put together first.
#[derive(Clone, Debug)]
pub struct Seed {
    pub position: Point,
    home: Point,
    /// The solid it is stuck to, which `home` is relative to.
    platform: Option<PlatformId>,
    motion: Motion,
    /// Seconds for which it cannot be lost, then on the ground without losing it.
    keep: f32,
    grace: f32,
    losing: bool,
    /// Seconds since something made it wobble, until that is over.
    wobble: Option<f32>,
}

impl Seed {
    fn home(&self, world: &World) -> Point {
        let platform = self.platform.and_then(|id| world.platform(id));
        let (x, y) = platform.map_or((0, 0), |platform| (platform.rect.x, platform.rect.y));
        point(self.home.x + x as f32, self.home.y + y as f32)
    }

    /// Hidden for a moment after the player loses it.
    pub fn is_visible(&self) -> bool {
        !matches!(self.motion, Motion::Returning { .. })
    }

    /// How large to draw it. 1 is its usual size.
    pub fn scale(&self) -> f32 {
        self.wobble
            .map_or(1.0, |time| 1.0 + 0.2 * wobble(time, SEED_WOBBLE_TIME))
    }

    fn update_wobble(&mut self) {
        self.wobble = self
            .wobble
            .map(|time| time + DELTA)
            .filter(|time| *time < SEED_WOBBLE_TIME);
    }

    /// Seeds must be kept off the ground. Returns true when this one is lost.
    fn is_lost(&mut self, visitor: &Visitor) -> bool {
        if self.keep > 0.0 {
            self.keep -= DELTA;
        } else if visitor.on_ground {
            self.losing = true;
        }
        if !self.losing {
            return false;
        }
        if self.grace <= 0.0 || visitor.speed.1 < 0.0 {
            return true;
        }
        if visitor.on_ground {
            self.grace -= DELTA;
        } else {
            self.grace = SEED_GRACE_TIME;
            self.losing = false;
        }
        false
    }
}

/// A strawberry of any sort. It is collected once the player has carried it to
/// safe ground, or a golden one to the end of the chapter.
#[derive(Clone, Debug)]
pub struct Strawberry {
    pub id: EntityId,
    pub position: Point,
    pub golden: bool,
    pub moon: bool,
    /// Already collected in an earlier run.
    pub ghost: bool,
    /// Still has its wings.
    pub winged: bool,
    /// Pieces to collect before the berry appears. Empty for most berries, and
    /// once it has appeared.
    pub seeds: Vec<Seed>,
    home: Point,
    motion: Motion,
    detached: Option<Detachment>,
    /// Counts up to `BERRY_COLLECT_TIME`.
    collect_timer: f32,
    /// Combo index to show when the collect clip ends.
    collecting: Option<u32>,
    /// All its seeds are gathered, but the scene has yet to show it.
    forming: bool,
    flap_speed: f32,
    /// Ticks since a dash scared it.
    fleeing: Option<u32>,
    /// Phase of the bobbing, in radians.
    wobble: f32,
    frame: u32,
    frame_timer: f32,
    gone: bool,
}

impl Strawberry {
    /// How far above or below `position` to draw it.
    pub fn bob(&self) -> f32 {
        if self.winged {
            0.0
        } else {
            self.wobble.sin() * 2.0
        }
    }

    /// Whether the collection animation is running.
    pub fn is_collecting(&self) -> bool {
        self.collecting.is_some()
    }

    /// Whether to draw it. It stays hidden until its seeds are gathered.
    pub fn is_visible(&self) -> bool {
        self.seeds.is_empty() && !self.forming
    }

    /// Whether the player holds all its seeds at once.
    fn is_complete(&self) -> bool {
        let is_held = |seed: &Seed| matches!(seed.motion, Motion::Following { .. });
        !self.seeds.is_empty() && self.seeds.iter().all(is_held)
    }

    /// Whether it trails the player.
    pub fn is_following(&self) -> bool {
        matches!(self.motion, Motion::Following { .. })
    }

    fn touch(&mut self, visitor: &Visitor, effects: &mut Effects) -> bool {
        if self.gone
            || self.is_following()
            || self.detached.as_ref().is_some_and(|flight| flight.progress < 1.0)
            || self.is_collecting()
            || !self.is_visible()
            || !centred_box_overlaps(self.position, 14.0, visitor.hurtbox)
        {
            return false;
        }
        self.detached = None;
        self.motion = Motion::Following {
            delay: BERRY_FOLLOW_DELAY,
        };
        if std::mem::take(&mut self.winged) {
            // It drops its wings before the idle animation starts.
            (self.frame, self.frame_timer) = (0, -BERRY_FOLLOW_DELAY);
        }
        effects.sound(
            if self.ghost {
                "event:/game/general/strawberry_blue_touch"
            } else {
                "event:/game/general/strawberry_touch"
            },
            self.position,
        );
        effects.push(Effect::StrawberryTouched {
            id: self.id.clone(),
            golden: self.golden,
        });
        true
    }

    fn collect(&mut self, combo: u32, effects: &mut Effects) {
        self.motion = Motion::Resting;
        self.collecting = Some(combo);
        self.frame = 0;
        self.frame_timer = 0.0;
        let colour = match self {
            Strawberry { moon: true, .. } => 3.0,
            Strawberry { ghost: true, .. } => 1.0,
            Strawberry { golden: true, .. } => 2.0,
            _ => 0.0,
        };
        effects.sound_with(
            "event:/game/general/strawberry_get",
            self.position,
            vec![("colour", colour), ("count", combo as f32)],
        );
        effects.push(Effect::StrawberryCollected {
            id: self.id.clone(),
            position: self.position,
            golden: self.golden,
            moon: self.moon,
            ghost: self.ghost,
            combo,
        });
    }

    fn advance_collect(&mut self, delta: f32, pending: &mut Vec<StrawberryPoints>) {
        self.frame_timer += delta;
        if self.frame_timer >= 0.07 {
            self.frame_timer -= 0.07;
            self.frame += 1;
            let frames = if self.moon { 4 } else { 5 };
            if self.frame == frames {
                let combo = self.collecting.take().expect("playing collect");
                pending.push(StrawberryPoints::new(self.position, combo, self.moon));
                self.gone = true;
            }
        }
    }

    /// Hovers around home, or escapes upwards.
    fn fly(&mut self, room_top: i32, effects: &mut Effects) {
        self.position.y += self.flap_speed * DELTA;
        let Some(ticks) = &mut self.fleeing else {
            self.flap_speed = approach(self.flap_speed, 20.0, 170.0 * DELTA);
            self.position.y = self.position.y.clamp(self.home.y - 5.0, self.home.y + 5.0);
            return;
        };
        // A hop, a pause to laugh, then away. The tick numbers are where the
        // original's 0.1 and 0.2 second waits end.
        match *ticks {
            7 => effects.sound("event:/game/general/strawberry_laugh", self.position),
            20 => effects.sound("event:/game/general/strawberry_flyaway", self.position),
            _ => {}
        }
        let seconds = |ticks: u32| ticks as f32 * DELTA;
        self.flap_speed = match *ticks {
            0..=20 => -200.0 * (1.0 - seconds(*ticks) / 0.25).max(0.0).powi(3),
            ticks => -200.0 * (seconds(ticks - 20) / 0.5).min(1.0),
        };
        *ticks += 1;
        self.gone |= self.position.y < (room_top - 16) as f32;
    }

    /// Sounds and wing beats that belong to a frame of the sprite.
    fn animate(&mut self, effects: &mut Effects) {
        let (delay, frames, pulse) = match self {
            Strawberry { winged: true, .. } => (0.08, 27, 25),
            Strawberry { moon: true, .. } => (0.1, 48, 30),
            Strawberry {
                golden: true,
                ghost: true,
                ..
            } => (0.08, 36, 30),
            Strawberry { golden: true, .. } => (0.08, 32, 30),
            Strawberry { ghost: true, .. } => (0.08, 36, 35),
            _ => (0.1, 36, 35),
        };
        self.frame_timer += DELTA;
        if self.frame_timer < delay {
            return;
        }
        self.frame_timer -= delay;
        self.frame = (self.frame + 1) % frames;
        if self.winged && self.fleeing.is_none() && self.frame % 9 == 4 {
            effects.sound("event:/game/general/strawberry_wingflap", self.position);
            self.flap_speed = -50.0;
        }
        if self.frame == pulse {
            effects.sound("event:/game/general/strawberry_pulse", self.position);
        }
    }

    /// Curves back home after the player lost it.
    fn fly_home(&mut self) {
        const PAUSE: f32 = 0.15;
        let Motion::Returning { from, elapsed } = &mut self.motion else {
            return;
        };
        *elapsed += DELTA;
        let (from, home) = (*from, self.home);
        let way = distance(from, home);
        let progress = (*elapsed - PAUSE) / (way / 100.0).max(0.4);
        if progress >= 1.0 || way == 0.0 {
            self.position = home;
            self.motion = Motion::Resting;
            return;
        }
        let t = (std::f32::consts::FRAC_PI_2 * progress.max(0.0)).sin();
        // The original picks a side at random. The ID keeps replays exact.
        let side = if self.id.id % 2 == 0 { 1.0 } else { -1.0 };
        let bend = side * (16.0 + ((way - 16.0) / 104.0).clamp(0.0, 1.0) * 80.0);
        let (x, y) = ((home.x - from.x) / way, (home.y - from.y) / way);
        let control = point(home.x + x * 16.0 - y * bend, home.y + y * 16.0 + x * bend);
        let curve = |from: f32, control: f32, to: f32| {
            let rest = 1.0 - t;
            rest * rest * from + 2.0 * rest * t * control + t * t * to
        };
        self.position = point(
            curve(from.x, control.x, home.x),
            curve(from.y, control.y, home.y),
        );
    }
}

/// A follower: a berry by index, or one of its seeds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Link {
    berry: usize,
    seed: Option<usize>,
}

/// A white splinter from seeds that have just met.
#[derive(Clone, Copy, Debug)]
pub struct Spark {
    /// The middle of the `particles/shatter` picture. Drop the fraction.
    pub position: Point,
    pub size: f32,
    /// In radians, clockwise.
    pub rotation: f32,
    speed: Point,
    full_size: f32,
    left: f32,
    length: f32,
}

impl Spark {
    /// `number` sets this one apart. The original throws dice, but replays must
    /// come out the same.
    fn new(center: Point, number: usize) -> Spark {
        // Splitmix64, which turns even small numbers into even noise.
        let mut state = number as u64;
        let mut roll = |low: f32, high: f32| {
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut bits = state;
            bits = (bits ^ (bits >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            low + (high - low) * ((bits ^ (bits >> 31)) >> 40) as f32 / (1 << 24) as f32
        };
        let rotation = roll(0.0, std::f32::consts::TAU);
        let speed = roll(100.0, 140.0);
        let full_size = roll(0.65, 0.95);
        let length = roll(0.3, 0.4);
        Spark {
            position: around(center, rotation, 4.0),
            size: full_size,
            rotation,
            speed: around(point(0.0, 0.0), rotation, speed),
            full_size,
            left: length,
            length,
        }
    }

    /// Returns whether it is still there.
    fn update(&mut self) -> bool {
        self.size = self.full_size * cube_out(self.left / self.length);
        self.left -= DELTA;
        self.position.x += self.speed.x * DELTA;
        self.position.y += self.speed.y * DELTA;
        let slowdown = 1e-5_f32.powf(DELTA);
        self.speed = point(self.speed.x * slowdown, self.speed.y * slowdown);
        self.left > 0.0
    }
}

/// The scene in which gathered seeds become a berry. It follows the original's
/// `CSGEN_StrawberrySeeds` tick by tick, with its way of counting time: a wait
/// ends on the tick after it has run out.
#[derive(Clone, Debug)]
struct Gathering {
    berry: usize,
    /// What to do once `wait` is over.
    step: Step,
    wait: f32,
    is_frozen: bool,
    /// `None` until the caller tells. There is no pan then.
    view: Option<View>,
    pan: Option<Pan>,
    flight: Option<Flight>,
    sparks: Vec<Spark>,
}

#[derive(Clone, Copy, Debug)]
enum Step {
    /// The player has just touched the last seed. The scene starts next tick.
    Touched,
    Start,
    Freeze,
    Spin,
    Meet,
    Appear,
    /// Turns the camera around, which starts to move a tick later.
    LookBack,
    Return {
        is_far: bool,
    },
    Arrive {
        is_far: bool,
    },
    End,
}

#[derive(Clone, Copy, Debug)]
struct View {
    camera: Point,
    /// Where the camera goes when the scene is over.
    home: Point,
}

#[derive(Clone, Copy, Debug)]
struct Pan {
    from: Point,
    to: Point,
    seconds: f32,
    progress: f32,
}

impl Pan {
    /// Moves the camera. Returns false once it has arrived.
    fn update(&mut self, camera: &mut Point) -> bool {
        if self.progress >= 1.0 {
            *camera = self.to;
            return false;
        }
        *camera = between(self.from, self.to, cube_in_out(self.progress));
        self.progress += DELTA / self.seconds;
        true
    }
}

impl Gathering {
    fn new(berry: usize) -> Gathering {
        Gathering {
            berry,
            step: Step::Touched,
            wait: 0.0,
            is_frozen: false,
            view: None,
            pan: None,
            flight: None,
            sparks: Vec::new(),
        }
    }

    /// Returns whether the scene is over.
    fn update(&mut self, berry: &mut Strawberry, room: Rect, effects: &mut Effects) -> bool {
        let has_ended = self.advance(berry, room, effects);
        berry.seeds.iter_mut().for_each(Seed::update_wobble);
        if let Some(flight) = &mut self.flight
            && !flight.update(&mut berry.seeds, berry.position)
        {
            self.flight = None;
            for seed in berry.seeds.drain(..) {
                for _ in 0..6 {
                    let number = self.sparks.len();
                    self.sparks.push(Spark::new(seed.position, number));
                }
            }
        }
        self.sparks.retain_mut(Spark::update);
        has_ended
    }

    /// Moves the camera and takes the next step when its time has come.
    fn advance(&mut self, berry: &mut Strawberry, room: Rect, effects: &mut Effects) -> bool {
        let mut has_arrived = false;
        if let (Some(pan), Some(view)) = (&mut self.pan, &mut self.view)
            && !pan.update(&mut view.camera)
        {
            self.pan = None;
            has_arrived = true;
        }
        if self.wait > 0.0 {
            self.wait -= DELTA;
            return false;
        }
        (self.step, self.wait) = match self.step {
            Step::Touched => (Step::Start, 0.0),
            Step::Start => {
                effects.sound("event:/game/general/seed_complete_main", berry.position);
                for seed in &mut berry.seeds {
                    seed.wobble = Some(0.0);
                }
                (Step::Freeze, 0.35)
            }
            Step::Freeze => {
                self.is_frozen = true;
                (Step::Spin, 0.1)
            }
            Step::Spin => {
                let starts: Vec<_> = berry.seeds.iter().map(|seed| seed.position).collect();
                let count = starts.len() as f32;
                let sum = |axis: fn(&Point) -> f32| starts.iter().map(axis).sum::<f32>();
                self.flight = Some(Flight::Spin {
                    middle: point(sum(|at| at.x) / count, sum(|at| at.y) / count),
                    starts,
                    left: SEED_SPIN_TIME,
                    left_of_half: SEED_SPIN_TIME / 2.0,
                    is_new: true,
                });
                // In a room smaller than the view, the top left edge wins.
                let within = |at: f32, start: i32, size: i32, view: i32| {
                    let start = start as f32;
                    (at - view as f32 / 2.0)
                        .min(start + (size - view) as f32)
                        .max(start)
                };
                self.pan = self.view.map(|view| Pan {
                    from: view.camera,
                    to: point(
                        within(berry.position.x, room.x, room.width, VIEW.0),
                        within(berry.position.y, room.y, room.height, VIEW.1),
                    ),
                    seconds: SEED_PAN_TIME,
                    progress: 0.0,
                });
                (Step::Meet, SEED_SPIN_TIME)
            }
            Step::Meet => {
                effects.sound("event:/game/general/seed_complete_berry", berry.position);
                let angle = |seed: &Seed| {
                    let (x, y) = (seed.position.x, seed.position.y);
                    (y - berry.position.y).atan2(x - berry.position.x)
                };
                self.flight = Some(Flight::Meet {
                    angles: berry.seeds.iter().map(angle).collect(),
                    left: SEED_MEET_TIME,
                });
                (Step::Appear, SEED_MEET_TIME)
            }
            Step::Appear => {
                berry.forming = false;
                effects.push(Effect::SetFlag(seed_flag(&berry.id)));
                (Step::LookBack, 0.5)
            }
            Step::LookBack => {
                let here = berry.position;
                let view = *self.view.get_or_insert(View {
                    camera: here,
                    home: here,
                });
                let way = distance(view.camera, view.home);
                self.pan = Some(Pan {
                    from: view.camera,
                    to: view.home,
                    seconds: way / SEED_PAN_SPEED,
                    progress: 0.0,
                });
                let is_far = way > SEED_PAN_FAR;
                (Step::Return { is_far }, 0.0)
            }
            // What follows the arrival comes a tick later.
            Step::Return { is_far } if has_arrived => (Step::Arrive { is_far }, 0.0),
            step @ Step::Return { .. } => (step, 0.0),
            Step::Arrive { is_far: true } => (Step::End, 0.25),
            Step::Arrive { is_far: false } | Step::End => return true,
        };
        false
    }
}

/// How gathered seeds move.
#[derive(Clone, Debug)]
enum Flight {
    /// They leave their places to circle the berry. The circle itself starts
    /// between them, and reaches the berry in the first half.
    Spin {
        starts: Vec<Point>,
        middle: Point,
        left: f32,
        left_of_half: f32,
        /// They only start next tick. In the original they have had their turn
        /// by the time the scene sends them off.
        is_new: bool,
    },
    /// They swing out once more, then meet where the berry will be.
    Meet { angles: Vec<f32>, left: f32 },
}

impl Flight {
    /// Moves the seeds. Returns false once they have met.
    fn update(&mut self, seeds: &mut [Seed], berry: Point) -> bool {
        use std::f32::consts::{FRAC_PI_2, TAU};
        let passed = |left: f32, length: f32| 1.0 - left.max(0.0) / length;
        match self {
            Flight::Spin {
                starts,
                middle,
                left,
                left_of_half,
                is_new,
            } => {
                if std::mem::take(is_new) {
                    return true;
                }
                *left -= DELTA;
                *left_of_half -= DELTA;
                let pull = passed(*left_of_half, SEED_SPIN_TIME / 2.0).powi(3);
                let turned = SEED_SPIN_TURNS * cube_in_out(passed(*left, SEED_SPIN_TIME));
                let center = between(*middle, berry, pull);
                let gap = TAU / seeds.len() as f32;
                for (number, (seed, start)) in seeds.iter_mut().zip(starts).enumerate() {
                    let angle = FRAC_PI_2 + (FRAC_PI_2 - gap * number as f32) - turned;
                    let place = around(center, angle, SEED_SPIN_RADIUS);
                    seed.position = between(*start, place, pull);
                }
                true
            }
            Flight::Meet { angles, left } => {
                *left -= DELTA;
                let t = passed(*left, SEED_MEET_TIME);
                let radius = SEED_SPIN_RADIUS * (1.0 - t * t * (4.0 * t - 3.0));
                for (seed, angle) in seeds.iter_mut().zip(angles) {
                    seed.position = around(berry, *angle - TAU * t.powi(3), radius);
                }
                *left > 0.0
            }
        }
    }
}

fn between(from: Point, to: Point, t: f32) -> Point {
    point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t)
}

/// The point this far from `center`. Angles go clockwise from the right.
fn around(center: Point, angle: f32, radius: f32) -> Point {
    let (sin, cos) = angle.sin_cos();
    point(center.x + cos * radius, center.y + sin * radius)
}

fn cube_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

fn cube_in_out(t: f32) -> f32 {
    if t <= 0.5 {
        (t * 2.0).powi(3) / 2.0
    } else {
        cube_out(t * 2.0 - 1.0) / 2.0 + 0.5
    }
}

/// The score sprite outlives the collected berry. All three glow colors
/// have the same sampling rules. The visual pickup burst is separate.
#[derive(Clone, Debug)]
struct StrawberryPoints {
    position: Point,
    delay: f32,
    frames: u8,
    frame: u8,
    timer: f32,
}

impl StrawberryPoints {
    fn new(position: Point, combo: u32, moon: bool) -> Self {
        // Sprites.xml: fade_wow, fade0, fade1..4 and fade5.
        let (delay, frames) = match (moon, combo.min(5)) {
            (true, _) => (0.1, 15),
            (false, 0) => (0.08, 18),
            (false, 5) => (0.07, 18),
            _ => (0.07, 17),
        };
        Self {
            position,
            delay,
            frames,
            frame: 0,
            timer: 0.0,
        }
    }

    /// Opacity of its light, which goes out within a quarter of a second.
    fn glow(&self) -> f32 {
        let age = f32::from(self.frame) * self.delay + self.timer;
        (1.0 - 4.0 * age).max(0.0)
    }

    fn advance(&mut self, delta: f32, camera: Point) {
        self.timer += delta;
        if self.timer >= self.delay {
            self.timer -= self.delay;
            self.frame += 1;
        }
        let left = camera.x.floor();
        let top = camera.y.floor();
        self.position.x = self
            .position
            .x
            .clamp(left + 8.0, left + VIEW.0 as f32 - 8.0);
        self.position.y =
            (self.position.y - 8.0 * delta).clamp(top + 8.0, top + VIEW.1 as f32 - 8.0);
    }
}

/// The berries that trail the player from one room to the next.
#[derive(Clone, Debug, Default)]
pub struct Train {
    points: Vec<StrawberryPoints>,
    berries: Vec<Strawberry>,
    trail: Vec<Point>,
    combo: u32,
    combo_timer: f32,
}

/// The entities of one room, plus any berries the player brought along.
#[derive(Clone, Debug)]
pub struct Entities {
    points: Vec<StrawberryPoints>,
    pending_points: Vec<StrawberryPoints>,
    berry_delta: f32,
    room: Rect,
    objects: Vec<Object>,
    blocks: Vec<FallingBlock>,
    checkpoints: Vec<Checkpoint>,
    summit_flags: Vec<SummitFlag>,
    /// Links hold indices into this, so berries stay in it when they are gone.
    berries: Vec<Strawberry>,
    links: Vec<Link>,
    /// Where the player has been, latest first.
    trail: Vec<Point>,
    combo: u32,
    combo_timer: f32,
    /// Whether the player stood where berries can be collected.
    was_safe: bool,
    /// Seconds since the room was loaded.
    time: f32,
    /// Areas that stop berries from being collected.
    berry_blockers: Vec<Rect>,
    /// Areas that collect golden berries.
    golden_goals: Vec<Rect>,
    checkpoint_blockers: Vec<Rect>,
    gathering: Option<Gathering>,
    /// How far the dark behind the gathering has come, from 0 to 1.
    dark: f32,
}

impl Entities {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        tour.all("berry", self.berries.iter_mut().map(|berry| &mut berry.position));
        let seeds = self.berries.iter_mut().flat_map(|berry| &mut berry.seeds);
        tour.all("seed", seeds.map(|seed| &mut seed.position));
        tour.all("points", self.points.iter_mut().map(|points| &mut points.position));
    }

    /// Creates a room's entities and adds its falling blocks to `world`.
    /// [`Entities::attach`] has to follow before the first tick.
    ///
    /// `train` comes from [`Entities::into_train`] of the room the player left.
    /// Pass an empty one after a death.
    pub fn load(room: &Room, save: &SaveData, world: &mut World, train: Train) -> Entities {
        let bounds = room.bounds;
        let mut entities = Entities {
            points: train.points,
            pending_points: Vec::new(),
            berry_delta: DELTA,
            room: Rect::new(bounds.x, bounds.y, bounds.width, bounds.height),
            objects: Vec::new(),
            blocks: Vec::new(),
            checkpoints: Vec::new(),
            summit_flags: Vec::new(),
            links: (0..train.berries.len())
                .filter(|&berry| train.berries[berry].is_following())
                .map(|berry| Link { berry, seed: None })
                .collect(),
            berries: train.berries,
            trail: train.trail,
            combo: train.combo,
            combo_timer: train.combo_timer,
            was_safe: false,
            time: 0.0,
            berry_blockers: areas(room, &room.entities, "blockField"),
            golden_goals: areas(room, &room.triggers, "goldenBerryCollectTrigger"),
            checkpoint_blockers: areas(room, &room.triggers, "checkpointBlockerTrigger"),
            gathering: None,
            dark: 0.0,
        };
        for entity in &room.entities {
            let id = EntityId::new(&room.name, entity.id);
            let carried = entities.berries.iter().any(|berry| berry.id == id);
            if !carried && !save.session().do_not_load.contains(&id) {
                entities.add(room, entity, id, save, world);
            }
        }
        entities.pick_spikes(room, save.session());
        entities
    }

    /// Chooses the images of all spikes. The original makes every entity of a
    /// room on one random sequence, which starts from the room's name, and then
    /// goes on with it as they join the room. This is a copy of that sequence:
    /// the level's own stream must not depend on looks.
    fn pick_spikes(&mut self, room: &Room, session: &Session) {
        let making = Making {
            area: session.area.id,
            room: &room.name,
            lightning_off: session.flag(crate::lightning::FLAG),
        };
        let mut sequence = Random::new(room.name.encode_utf16().map(i32::from).sum());
        for entity in &room.entities {
            pass_over(entity, making, &mut sequence);
        }
        for object in &mut self.objects {
            if let Object::Fixture(fixture) = object
                && let FixtureKind::Spikes { art } = &mut fixture.kind
            {
                let size = match fixture.direction {
                    Direction::Up | Direction::Down => fixture.rect.width,
                    Direction::Left | Direction::Right => fixture.rect.height,
                };
                art.pick(size, &mut sequence);
            }
        }
    }

    /// Fixes spikes, springs and seeds to the platforms next to them. Call it
    /// once, when all of the room's platforms are in `world`: in the original,
    /// platforms take hold of these after everything has joined the room, so it
    /// does not matter which of them the map names first.
    pub fn attach(&mut self, world: &World) {
        for object in &mut self.objects {
            if let Object::Fixture(fixture) = object {
                fixture.attach(world);
            }
        }
        for seed in self
            .berries
            .iter_mut()
            .flat_map(|berry| &mut berry.seeds)
        {
            let mut solids = world.platforms().iter();
            let holder = solids.find(|platform| {
                platform.kind == PlatformKind::Solid
                    && centred_box_overlaps(seed.position, 12.0, platform.rect)
            });
            if let Some(holder) = holder {
                seed.platform = Some(holder.id);
                seed.home.x -= holder.rect.x as f32;
                seed.home.y -= holder.rect.y as f32;
            }
        }
    }

    fn add(
        &mut self,
        room: &Room,
        entity: &maps::Entity,
        id: EntityId,
        save: &SaveData,
        world: &mut World,
    ) {
        let flag = |key, default| entity.attributes.bool(key).unwrap_or(default);
        let text = |key| entity.attributes.text(key).unwrap_or_default();
        let (width, height) = (entity.width, entity.height);
        let place = |local: Point| {
            point(
                room.bounds.x as f32 + local.x,
                room.bounds.y as f32 + local.y,
            )
        };
        let position = place(entity.position);
        // Boxes given relative to the position. Everything that has one sits
        // on whole pixels in the original maps.
        let area = |x, y, width, height| {
            Rect::new(position.x as i32 + x, position.y as i32 + y, width, height)
        };

        let spikes = |direction, rect| {
            let style = match text("type").as_ref() {
                "" | "default" => SpikeArt::area_style(save.session().area.id).to_owned(),
                style => style.to_owned(),
            };
            let art = match style.as_str() {
                "tentacles" => SpikeArt::Tentacles(Vec::new()),
                _ => SpikeArt::Tiles {
                    style,
                    picks: Vec::new(),
                },
            };
            Object::Fixture(Fixture {
                kind: FixtureKind::Spikes { art },
                direction,
                rect,
                shown: true,
                platform: None,
                recoil: Recoil::default(),
            })
        };
        let spring = |direction, rect| {
            Object::Fixture(Fixture {
                kind: FixtureKind::Spring {
                    player_can_use: flag("playerCanUse", true),
                },
                direction,
                rect,
                shown: true,
                platform: None,
                recoil: Recoil::default(),
            })
        };

        match entity.name.as_str() {
            "spikesUp" => self
                .objects
                .push(spikes(Direction::Up, area(0, -3, width, 3))),
            "spikesDown" => self
                .objects
                .push(spikes(Direction::Down, area(0, 0, width, 3))),
            "spikesLeft" => self
                .objects
                .push(spikes(Direction::Left, area(-3, 0, 3, height))),
            "spikesRight" => self
                .objects
                .push(spikes(Direction::Right, area(0, 0, 3, height))),
            "spring" => self
                .objects
                .push(spring(Direction::Up, area(-8, -6, 16, 6))),
            // Named after the wall it hangs on, not the way it throws.
            "wallSpringLeft" => self
                .objects
                .push(spring(Direction::Right, area(0, -8, 6, 16))),
            "wallSpringRight" => self
                .objects
                .push(spring(Direction::Left, area(-6, -8, 6, 16))),
            "refill" => self.objects.push(Object::Refill(Refill {
                position,
                two_dashes: flag("twoDash", false),
                one_use: flag("oneUse", false),
                respawn_timer: 0.0,
                glow: 1.0,
                sway: Wave::scattered(position.x, position.y),
                updated_before_player: false,
            })),
            "fallingBlock" => {
                let tile = text("tiletype").chars().next().unwrap_or('3');
                let id = world.add_solid(area(0, 0, width, height));
                world.set_surface_sound(
                    id,
                    crate::gameplay::footsteps::tile_sound_index(tile),
                );
                self.blocks.push(FallingBlock {
                    id,
                    entity: entity.id,
                    tile,
                    behind: flag("behind", false),
                    shaking: false,
                    climb_fall: flag("climbFall", true),
                    triggered: false,
                    fall: Fall::Waiting,
                    dust_draws: 0,
                    wait: 0.0,
                });
            }
            "checkpoint" => {
                let known = save
                    .mode_stats(save.session().area)
                    .checkpoints
                    .contains(&room.name);
                self.checkpoints.push(Checkpoint {
                    position,
                    start: entity.nodes.first().map_or(position, |node| place(*node)),
                    background: text("bg").into_owned(),
                    lit: known,
                    triggered: known,
                    shown: 0.0,
                    is_old: known,
                });
            }
            "summitcheckpoint" => {
                let number = entity.attributes.int("number").unwrap_or(0);
                let nearest = room
                    .spawns
                    .iter()
                    .copied()
                    .min_by(|a, b| distance(*a, position).total_cmp(&distance(*b, position)));
                self.summit_flags.push(SummitFlag {
                    position,
                    number,
                    respawn: nearest.unwrap_or(position),
                    raised: save.session().flag(&format!("summit_checkpoint_{number}")),
                    fresh: true,
                });
            }
            "strawberry" | "goldenBerry" | "memorialTextController"
                if berry_is_available(&entity.name, room, save) =>
            {
                let golden = entity.name != "strawberry";
                let gathered = save.session().flag(&seed_flag(&id));
                let nodes: &[Point] = if gathered { &[] } else { &entity.nodes };
                self.berries.push(Strawberry {
                    position,
                    golden,
                    moon: flag("moon", false),
                    ghost: save.has_strawberry(save.session().area, &id),
                    winged: flag("winged", false) || entity.name == "memorialTextController",
                    seeds: nodes
                        .iter()
                        .map(|node| Seed {
                            position: place(*node),
                            home: place(*node),
                            platform: None,
                            motion: Motion::Resting,
                            keep: 0.0,
                            grace: 0.0,
                            losing: false,
                            wobble: None,
                        })
                        .collect(),
                    id,
                    home: position,
                    detached: None,
                    motion: Motion::Resting,
                    collect_timer: 0.0,
                    collecting: None,
                    forming: false,
                    flap_speed: 0.0,
                    fleeing: None,
                    wobble: 0.0,
                    frame: 0,
                    frame_timer: 0.0,
                    gone: false,
                });
            }
            _ => {}
        }
    }

    /// Spikes, springs and refills, in map order.
    pub fn objects(&self) -> &[Object] {
        &self.objects
    }

    /// The position of a block is that of its platform in the [`World`].
    pub fn blocks(&self) -> &[FallingBlock] {
        &self.blocks
    }

    pub(crate) fn set_berry_delta(&mut self, delta: f32) {
        self.berry_delta = delta;
    }

    pub(crate) fn transition_berries(&mut self) {
        for berry in &mut self.berries {
            if berry.is_collecting() {
                berry.advance_collect(self.berry_delta, &mut self.pending_points);
            }
        }
    }

    /// CollectRoutine has TransitionUpdate but only its points have Persistent.
    pub(crate) fn finish_transition(&mut self) {
        for berry in &mut self.berries {
            if berry.collecting.take().is_some() {
                berry.gone = true;
            }
        }
    }

    /// The scores that still glow: where, and how strongly from 0 to 1.
    pub(crate) fn score_glows(&self) -> impl Iterator<Item = (Point, f32)> + '_ {
        let scores = self.points.iter().map(|it| (it.position, it.glow()));
        scores.filter(|(_, glow)| *glow > 0.0)
    }

    pub(crate) fn update_points(&mut self, clock: f32, camera: Point) -> u32 {
        let delta = self.berry_delta;
        let glow = calc::scene_interval(clock, delta, 0.06);
        let mut draws = 0;
        self.points.retain_mut(|points| {
            points.advance(delta, camera);
            // OnFinish queues removal. The last update still emits.
            if glow && points.frame > 11 {
                draws += 6;
            }
            points.frame < points.frames
        });
        // Scene.Add takes effect before the next update. Resolve overlap
        // in insertion order, before either sprite moves again.
        for new in self.pending_points.drain(..) {
            self.points.retain(|old| {
                let dx = old.position.x - new.position.x;
                let dy = old.position.y - new.position.y;
                dx * dx + dy * dy > 256.0
            });
            self.points.push(new);
        }
        draws
    }

    /// Strawberry.Update checks the leader after OnCollect has detached it.
    /// A pickup already glows while its follow delay is still positive.
    pub(crate) fn particle_draws(&self, glow: bool, shake: bool) -> u32 {
        let mut draws = 0;
        if glow {
            draws += 6 * self.strawberries().filter(|berry| berry.is_following()).count() as u32;
        }
        for block in &self.blocks {
            draws += block.dust_draws;
            if shake && block.shaking {
                draws += 2;
            }
        }
        draws
    }

    pub fn checkpoints(&self) -> &[Checkpoint] {
        &self.checkpoints
    }

    pub fn summit_flags(&self) -> &[SummitFlag] {
        &self.summit_flags
    }

    pub fn strawberries(&self) -> impl Iterator<Item = &Strawberry> {
        self.berries.iter().filter(|berry| !berry.gone)
    }

    /// Shows or hides the spikes and springs fixed to a platform, for platforms
    /// that break and come back. Hidden ones still follow the platform, and
    /// still go away when it is removed from the [`World`].
    pub fn show_fixtures(&mut self, platform: PlatformId, shown: bool) {
        for object in &mut self.objects {
            if let Object::Fixture(fixture) = object
                && fixture.platform.is_some_and(|(id, ..)| id == platform)
            {
                fixture.shown = shown;
                if shown {
                    // As in the original, only the wobble goes on.
                    fixture.recoil.frame = None;
                }
            }
        }
    }

    /// The springs that are shown, including those that do nothing for the
    /// player. These are the ones that holdables can touch.
    pub fn springs(&self) -> impl Iterator<Item = &Fixture> {
        self.objects.iter().filter_map(|object| match object {
            Object::Fixture(fixture) if fixture.is_ready_spring() => Some(fixture),
            _ => None,
        })
    }

    /// Call this when a spring threw something other than the player, for
    /// `holdables::Effect::SpringBounced`. `index` is its place in
    /// [`Entities::springs`], and holds until the next call to
    /// [`Entities::touch`], [`Entities::update`] or [`Entities::show_fixtures`].
    ///
    /// It starts the spring's animation and sets off the falling block it is
    /// fixed to. It plays no sound, since the holdable already asked for that.
    /// If the spring is fixed to a platform from another module, this returns
    /// that platform, because the original's move blocks start to move and its
    /// floating blocks give way. Floating blocks also need the direction of the
    /// spring, so read that from [`Entities::springs`] before calling this.
    ///
    /// Panics if there is no such spring.
    pub fn spring_bounced(&mut self, index: usize) -> Option<PlatformId> {
        let mut springs = self.objects.iter_mut().filter_map(|object| match object {
            Object::Fixture(fixture) if fixture.is_ready_spring() => Some(fixture),
            _ => None,
        });
        let spring = springs.nth(index).expect("no such spring");
        spring.recoil(&mut self.blocks)
    }

    /// Sets off the first falling block that is in `area`, which a Kevin has run
    /// into. Call it after [`Entities::update`]. `is_later` tells of an entity of
    /// the map whether its turn is still to come after the Kevin's: such a block
    /// begins in this tick, others in the next.
    #[must_use]
    pub fn crush(
        &mut self,
        area: Rect,
        world: &World,
        is_later: impl FnOnce(i32) -> bool,
    ) -> Vec<Effect> {
        let mut effects = Effects(Vec::new());
        for block in &mut self.blocks {
            let platform = world.platform(block.id);
            let Some(platform) = platform.filter(|it| it.collidable && it.rect.overlaps(area))
            else {
                continue;
            };
            block.triggered = true;
            if block.fall == Fall::Waiting && is_later(block.entity) {
                block.start_shaking(platform.rect, &mut effects);
            }
            break;
        }
        effects.0
    }

    /// All spikes that are shown, for the player's own movement rules. Spikes
    /// that point down do not block ledges; the others do.
    pub fn spikes(&self) -> impl Iterator<Item = (Direction, Rect)> {
        self.objects.iter().filter_map(|object| match object {
            Object::Fixture(
                fixture @ Fixture {
                    kind: FixtureKind::Spikes { .. },
                    shown: true,
                    ..
                },
            ) => Some((fixture.direction, fixture.rect)),
            _ => None,
        })
    }

    /// The golden berry the player carries, if any. Dying with one restarts the
    /// chapter in the berry's room. Ask before [`Entities::lose_followers`].
    pub fn golden_berry(&self) -> Option<&EntityId> {
        self.berries
            .iter()
            .find(|berry| berry.golden && berry.is_following())
            .map(|berry| &berry.id)
    }

    /// Whether the player holds a strawberry seed, for `weather::Around`. Seeds
    /// that are joining into a berry still count, until the berry appears.
    pub fn is_seed_held(&self) -> bool {
        self.berries
            .iter()
            .flat_map(|berry| &berry.seeds)
            .any(|seed| matches!(seed.motion, Motion::Following { .. }))
    }

    /// Whether the scene of gathered seeds holds the game still. The player,
    /// the weather and all else must wait, and the level's sounds pause. Call
    /// only [`Entities::update`] and [`Entities::aim_camera`] then. `update`
    /// moves nothing but the scene.
    ///
    /// The scene starts a little earlier, on the tick after the last seed was
    /// touched. See [`Entities::gathering`].
    pub fn is_frozen(&self) -> bool {
        self.gathering.as_ref().is_some_and(|scene| scene.is_frozen)
    }

    /// The berry whose gathered seeds are becoming whole, for as long as the
    /// scene lasts. The main music is mute meanwhile, and the pause menu can
    /// skip the scene. Draw this berry, its seeds and the [`Entities::sparks`]
    /// in front of the dark.
    pub fn gathering(&self) -> Option<&Strawberry> {
        let scene = self.gathering.as_ref()?;
        Some(&self.berries[scene.berry])
    }

    /// How dark it is behind the gathering, from 0 to 1. Cover the level with
    /// black at 0.425 times this opacity, and draw blowing snow at 1 minus this.
    /// It outlasts the scene.
    pub fn gathering_dark(&self) -> f32 {
        self.dark
    }

    pub fn sparks(&self) -> &[Spark] {
        self.gathering.as_ref().map_or(&[], |scene| &scene.sparks)
    }

    /// Takes the camera to the forming berry and back. Call this at the end of
    /// every tick, after the camera followed the player. `camera` is the top
    /// left corner of the view, and `home` is where it belongs for the player.
    /// If this returns a point, put the camera there.
    pub fn aim_camera(&mut self, camera: Point, home: Point) -> Option<Point> {
        let scene = self.gathering.as_mut()?;
        if matches!(scene.step, Step::Touched | Step::Start) {
            return None;
        }
        // It returns to where it belonged as the scene started, even if the
        // player went on a little.
        let view = scene.view.get_or_insert(View { camera, home });
        // The game goes on until the end of the tick in which it freezes.
        if matches!(scene.step, Step::Freeze | Step::Spin) {
            view.camera = camera;
        }
        scene.is_frozen.then_some(view.camera)
    }

    /// Ends the scene of gathered seeds early, with the berry in its place. Put
    /// the camera where it belongs for the player, and stop the sound
    /// `event:/game/general/seed_complete_main`.
    pub fn skip_gathering(&mut self) -> Vec<Effect> {
        let mut effects = Effects::default();
        if let Some(scene) = self.gathering.take() {
            let berry = &mut self.berries[scene.berry];
            self.links
                .retain(|link| link.berry != scene.berry || link.seed.is_none());
            berry.seeds.clear();
            if std::mem::take(&mut berry.forming) {
                effects.push(Effect::SetFlag(seed_flag(&berry.id)));
            }
        }
        effects.0
    }

    pub(crate) fn detach_strawberries(&mut self, target: Point, global: bool) -> Vec<Effect> {
        let mut effects = Effects::default();
        for link in self.links.iter().rev().filter(|link| link.seed.is_none()) {
            let berry = &mut self.berries[link.berry];
            berry.motion = Motion::Resting;
            berry.collect_timer = 0.0;
            berry.detached = Some(Detachment {
                from: berry.position,
                target,
                progress: 0.0,
                step: DELTA / (distance(berry.position, target) / 200.0).max(DELTA),
                global,
            });
            effects.sound(
                "event:/new_content/game/10_farewell/strawberry_gold_detach",
                berry.position,
            );
        }
        self.links.retain(|link| link.seed.is_some());
        effects.0
    }

    /// Only global detachments survive a death and reload of the level.
    pub(crate) fn global_train(&self) -> Train {
        Train {
            berries: self.berries.iter()
                .filter(|berry| berry.detached.as_ref().is_some_and(|flight| flight.global))
                .cloned()
                .collect(),
            ..Train::default()
        }
    }

    /// Sends every follower home, as when the player dies.
    pub fn lose_followers(&mut self) {
        for Link { berry, seed } in std::mem::take(&mut self.links) {
            let berry = &mut self.berries[berry];
            if berry.forming {
                // Gathered seeds can no longer be lost.
                continue;
            }
            let (motion, position) = match seed {
                Some(seed) => {
                    let seed = &mut berry.seeds[seed];
                    (&mut seed.motion, seed.position)
                }
                None => (&mut berry.motion, berry.position),
            };
            *motion = Motion::Returning {
                from: position,
                elapsed: 0.0,
            };
        }
    }

    /// Starts the collection of every berry that follows the player, in train
    /// order. The caller applies the returned effects through its usual path,
    /// which records each berry once and plays its collection presentation.
    pub fn collect_followers(&mut self) -> Vec<Effect> {
        let followers: Vec<usize> = self
            .links
            .iter()
            .filter(|link| {
                link.seed.is_none()
                    && self.berries[link.berry].is_following()
                    && !self.berries[link.berry].gone
                    && !self.berries[link.berry].is_collecting()
            })
            .map(|link| link.berry)
            .collect();
        self.links
            .retain(|link| link.seed.is_some() || !followers.contains(&link.berry));
        let mut effects = Effects::default();
        for index in followers {
            let combo = self.combo;
            self.berries[index].collect(combo, &mut effects);
            self.combo += 1;
            self.combo_timer = COMBO_TIME;
        }
        effects.0
    }

    /// Leaves the room with the berries that follow the player. Seeds stay.
    pub fn into_train(self) -> Train {
        let mut berries: Vec<_> = self.berries.into_iter().map(Some).collect();
        let mut carried: Vec<_> = self.links.iter()
            .filter(|link| link.seed.is_none())
            .filter_map(|link| berries[link.berry].take())
            .collect();
        carried.extend(
            berries
                .into_iter()
                .flatten()
                .filter(|berry| berry.detached.is_some() || berry.is_collecting()),
        );
        Train {
            berries: carried,
            points: self.points,
            trail: self.trail,
            combo: self.combo,
            combo_timer: self.combo_timer,
        }
    }

    /// Spent crystals move from depth -100 to 8999, ahead of the player.
    /// A crystal that comes back here can be taken again this turn, but
    /// changing depth does not give it a second update.
    pub fn before_player(&mut self) -> Vec<Effect> {
        let mut effects = Effects::default();
        for object in &mut self.objects {
            if let Object::Refill(refill) = object
                && refill.respawn_timer > 0.0
                && refill.respawn_timer < REFILL_RESPAWN_TIME
            {
                refill.update(&mut effects);
                refill.updated_before_player = true;
            }
        }
        effects.0
    }

    /// Lets the player touch things. Call it after they have moved. Nothing
    /// follows a [`Effect::Kill`].
    pub fn touch(&mut self, world: &World, visitor: &Visitor) -> Vec<Effect> {
        let mut effects = Effects::default();
        let mut visitor = *visitor;
        self.follow_platforms(world);

        for object in &mut self.objects {
            match object {
                Object::Fixture(fixture)
                    if fixture.shown && fixture.rect.overlaps(visitor.hurtbox) =>
                {
                    fixture.touch(&mut visitor, &mut self.blocks, &mut effects);
                }
                Object::Refill(refill)
                    if centred_box_overlaps(refill.position, 16.0, visitor.hurtbox) =>
                {
                    refill.touch(&mut visitor, &mut effects);
                }
                _ => {}
            }
            if matches!(effects.0.last(), Some(Effect::Kill { .. })) {
                break;
            }
        }
        if matches!(effects.0.last(), Some(Effect::Kill { .. })) {
            return effects.0;
        }

        for (index, berry) in self.berries.iter_mut().enumerate() {
            if berry.touch(&visitor, &mut effects) {
                self.links.push(Link {
                    berry: index,
                    seed: None,
                });
            }
            touch_seeds(index, berry, &visitor, &mut self.links, &mut effects);
            // Even if two berries were complete at once, one scene is enough.
            if self.gathering.is_none() && berry.is_complete() {
                berry.forming = true;
                self.gathering = Some(Gathering::new(index));
                effects.push(Effect::SeedsGathered {
                    id: berry.id.clone(),
                });
            }
        }
        effects.0
    }

    /// Runs one tick. Pass `None` for the visitor while there is no player.
    pub fn update(&mut self, world: &mut World, visitor: Option<&Visitor>) -> Vec<Effect> {
        let mut effects = Effects::default();
        self.time += DELTA;
        if self.is_frozen() {
            self.update_gathering(&mut effects);
            return effects.0;
        }

        if let Some(visitor) = visitor {
            self.update_checkpoints(visitor, &mut effects);
            self.pull_followers(visitor);
        }
        let room = self.room;
        self.blocks
            .retain_mut(|block| block.update(world, room, visitor, &mut effects));
        self.follow_platforms(world);
        self.objects.retain_mut(|object| match object {
            Object::Fixture(fixture) => {
                fixture.recoil.update();
                true
            }
            Object::Refill(refill) => {
                if !std::mem::take(&mut refill.updated_before_player) {
                    refill.update(&mut effects);
                }
                !(refill.one_use && refill.respawn_timer > 0.0)
            }
        });

        self.combo_timer -= DELTA;
        if self.combo_timer <= 0.0 {
            self.combo = 0;
        }
        let is_safe = visitor.is_some_and(|visitor| self.is_safe(world, visitor));
        let was_safe = std::mem::replace(&mut self.was_safe, is_safe);
        let safe = is_safe && (was_safe || !visitor.is_some_and(|visitor| visitor.flies_in));
        for index in 0..self.berries.len() {
            if !self.berries[index].gone {
                self.update_berry(index, visitor, safe, &mut effects);
                self.update_seeds(index, world, visitor, &mut effects);
            }
        }
        self.update_gathering(&mut effects);
        effects.0
    }

    /// Runs a tick of the scene in which seeds become a berry.
    fn update_gathering(&mut self, effects: &mut Effects) {
        let was_frozen = self.is_frozen();
        if let Some(scene) = &mut self.gathering {
            let index = scene.berry;
            let berry = &mut self.berries[index];
            let is_starting = matches!(scene.step, Step::Start);
            let has_ended = scene.update(berry, self.room, effects);
            if is_starting {
                // From here on the seeds stay where they are.
                self.links
                    .retain(|link| link.berry != index || link.seed.is_none());
            }
            // The dark stays until the tick after the scene.
            let rate = if scene.is_frozen { 3.0 } else { -3.0 };
            self.dark = (self.dark + rate * DELTA).clamp(0.0, 1.0);
            if has_ended {
                self.gathering = None;
            }
            if was_frozen {
                // The only other thing that moves.
                self.update_berry(index, None, false, effects);
            }
        } else {
            self.dark = (self.dark - 3.0 * DELTA).max(0.0);
        }
    }

    /// Catches up with platforms that have moved. The original moves both at
    /// once, so call it after whatever moves platforms later than
    /// [`Entities::update`].
    pub(crate) fn follow_platforms(&mut self, world: &World) {
        self.objects.retain_mut(|object| match object {
            Object::Fixture(fixture) => fixture.follow(world),
            Object::Refill(_) => true,
        });
    }

    fn update_checkpoints(&mut self, visitor: &Visitor, effects: &mut Effects) {
        for checkpoint in self.checkpoints.iter_mut().filter(|point| !point.triggered) {
            // One chance only: a player who starts in a blocker never lights it
            // in this visit.
            checkpoint.triggered = true;
            if !touches_any(&self.checkpoint_blockers, visitor) {
                checkpoint.lit = true;
                effects.push(Effect::CheckpointReached);
            }
        }
        for checkpoint in self.checkpoints.iter_mut().filter(|point| point.lit) {
            checkpoint.shown += DELTA;
        }
        for flag in &mut self.summit_flags {
            flag.update(visitor, effects);
        }
    }

    /// Whether the player stands where berries can be collected.
    fn is_safe(&self, world: &World, visitor: &Visitor) -> bool {
        let ground = world.ground_below(visitor.hitbox, 1, true);
        let on_loose_block = self
            .blocks
            .iter()
            .any(|block| ground == Some(Surface::Platform(block.id)) && !block.is_safe());
        visitor.on_safe_ground && !on_loose_block && !touches_any(&self.berry_blockers, visitor)
    }

    /// Records the player's path and draws each follower towards its place on it.
    fn pull_followers(&mut self, visitor: &Visitor) {
        const INTERVAL: f32 = 0.02;
        let feet = visitor.feet();
        let target = point(feet.x, feet.y - 8.0);
        let is_due = calc::scene_interval(self.time, DELTA, INTERVAL);
        let has_moved = |latest: &Point| distance(target, *latest) >= TRAIL_SPACING;
        if is_due && self.trail.first().is_none_or(has_moved) {
            self.trail.insert(0, target);
            self.trail.truncate(TRAIL_LENGTH);
        }

        let pull = 1.0 - 0.01_f32.powf(DELTA);
        let places = self.trail.iter().skip(FOLLOWER_GAP).step_by(FOLLOWER_GAP);
        for (link, place) in self.links.iter().zip(places) {
            let berry = &mut self.berries[link.berry];
            let (motion, position) = match link.seed {
                Some(seed) => {
                    let seed = &mut berry.seeds[seed];
                    (&mut seed.motion, &mut seed.position)
                }
                None => (&mut berry.motion, &mut berry.position),
            };
            if matches!(motion, Motion::Following { delay } if *delay <= 0.0) {
                position.x += (place.x - position.x) * pull;
                position.y += (place.y - position.y) * pull;
            }
        }
    }

    fn update_berry(
        &mut self,
        index: usize,
        visitor: Option<&Visitor>,
        safe: bool,
        effects: &mut Effects,
    ) {
        let place = self.links.iter().position(|link| {
            *link
                == Link {
                    berry: index,
                    seed: None,
                }
        });
        // Berries are collected one at a time, from the front. Golden ones do
        // not hold up the rest.
        let is_first = place.is_some_and(|place| {
            !self.links[..place]
                .iter()
                .any(|link| link.seed.is_none() && !self.berries[link.berry].golden)
        });
        let berry = &mut self.berries[index];
        if !berry.is_visible() {
            return;
        }
        if berry.is_collecting() {
            berry.advance_collect(self.berry_delta, &mut self.pending_points);
            return;
        }

        if let Some(flight) = &mut berry.detached
            && flight.progress < 1.0
        {
            flight.advance(&mut berry.position);
            return;
        }

        if !berry.winged {
            berry.wobble += DELTA * 4.0;
        }
        let is_ready = matches!(berry.motion, Motion::Following { delay } if delay <= 0.0);
        if is_ready && is_first {
            let arrived = if berry.golden {
                visitor.is_some_and(|visitor| {
                    touches_any(&self.golden_goals, visitor)
                        && !touches_any(&self.berry_blockers, visitor)
                })
            } else {
                safe
            };
            if arrived {
                berry.collect_timer += DELTA;
            } else {
                berry.collect_timer = berry.collect_timer.min(0.0);
            }
            if berry.collect_timer > BERRY_COLLECT_TIME {
                berry.collect(self.combo, effects);
                self.combo += 1;
                self.combo_timer = COMBO_TIME;
                self.links.retain(|link| link.berry != index);
                return;
            }
        } else {
            if place.is_some_and(|place| place > 0) {
                // Leaves a gap between two collections.
                berry.collect_timer = -BERRY_COLLECT_TIME;
            }
            if berry.winged {
                if visitor.is_some_and(|visitor| visitor.dashed) {
                    berry.fleeing.get_or_insert(0);
                }
                berry.fly(self.room.y, effects);
            }
        }
        berry.fly_home();
        berry.animate(effects);
        if let Motion::Following { delay } = &mut berry.motion {
            *delay = (*delay - DELTA).max(0.0);
        }
    }

    fn update_seeds(
        &mut self,
        index: usize,
        world: &World,
        visitor: Option<&Visitor>,
        effects: &mut Effects,
    ) {
        let berry = &mut self.berries[index];
        if berry.forming {
            return;
        }
        for (number, seed) in berry.seeds.iter_mut().enumerate() {
            let home = seed.home(world);
            seed.update_wobble();
            match &mut seed.motion {
                Motion::Resting => seed.position = home,
                Motion::Following { delay } => {
                    *delay = (*delay - DELTA).max(0.0);
                    if visitor.is_some_and(|visitor| seed.is_lost(visitor)) {
                        effects.sound("event:/game/general/seed_poof", seed.position);
                        seed.motion = Motion::Returning {
                            from: seed.position,
                            elapsed: 0.0,
                        };
                        let link = Link {
                            berry: index,
                            seed: Some(number),
                        };
                        self.links.retain(|other| *other != link);
                    }
                }
                Motion::Returning { elapsed, .. } => {
                    *elapsed += DELTA;
                    if *elapsed >= 0.35 + number as f32 * 0.1 {
                        seed.motion = Motion::Resting;
                        seed.position = home;
                        effects.sound_with(
                            "event:/game/general/seed_reappear",
                            home,
                            vec![("count", number as f32)],
                        );
                    }
                }
            }
        }
    }
}

fn touch_seeds(
    index: usize,
    berry: &mut Strawberry,
    visitor: &Visitor,
    links: &mut Vec<Link>,
    effects: &mut Effects,
) {
    for (number, seed) in berry.seeds.iter_mut().enumerate() {
        // Seeds inside a solid can be reached from outside it.
        let size = if seed.platform.is_some() { 24.0 } else { 12.0 };
        if seed.motion != Motion::Resting
            || !centred_box_overlaps(seed.position, size, visitor.hurtbox)
        {
            continue;
        }
        seed.motion = Motion::Following {
            delay: SEED_FOLLOW_DELAY,
        };
        (seed.keep, seed.grace, seed.losing) = (SEED_KEEP_TIME, SEED_GRACE_TIME, false);
        seed.wobble = Some(0.0);
        links.push(Link {
            berry: index,
            seed: Some(number),
        });
        effects.sound_with(
            "event:/game/general/seed_touch",
            seed.position,
            vec![("count", number as f32)],
        );
    }
}

/// The session flag that says a berry's seeds have been gathered.
fn seed_flag(id: &EntityId) -> String {
    format!("collected_seeds_of_{}:{}", id.level, id.id)
}

/// Golden berries only appear in a run that can still earn them.
fn berry_is_available(name: &str, room: &Room, save: &SaveData) -> bool {
    let session = save.session();
    match name {
        "goldenBerry" => {
            let unlocked = (save.unlocked_modes() >= 3 || save.debug_mode)
                && save.mode_stats(session.area).completed;
            let is_deathless = session.deaths == 0
                || session.furthest_seen_level.as_deref() == Some(room.name.as_str());
            (save.cheat_mode || unlocked) && is_deathless
        }
        "memorialTextController" => session.dashes == 0 && session.started_from_beginning,
        _ => true,
    }
}

fn areas(room: &Room, entities: &[maps::Entity], name: &str) -> Vec<Rect> {
    entities
        .iter()
        .filter(|entity| entity.name == name)
        .map(|entity| {
            Rect::new(
                room.bounds.x + entity.position.x as i32,
                room.bounds.y + entity.position.y as i32,
                entity.width,
                entity.height,
            )
        })
        .collect()
}

fn touches_any(areas: &[Rect], visitor: &Visitor) -> bool {
    areas.iter().any(|area| area.overlaps(visitor.hitbox))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::maps::{Map, Value};
    use crate::save::{AreaKey, AreaMode, MapFacts, TheoSisterNames};
    use crate::solids::{RoomTiles, TileMap};
    use std::sync::atomic::{AtomicU32, Ordering};

    const ROOM: Rect = Rect::new(320, 0, 320, 184);

    /// Writes a map file, since only `maps::load` can make a [`Room`].
    struct Writer {
        table: Vec<String>,
        body: Vec<u8>,
    }

    impl Writer {
        fn string(out: &mut Vec<u8>, text: &str) {
            assert!(text.len() < 128);
            out.push(text.len() as u8);
            out.extend(text.as_bytes());
        }

        fn name(&mut self, name: &str) {
            let index = self.table.iter().position(|entry| entry == name);
            let index = index.unwrap_or_else(|| {
                self.table.push(name.to_owned());
                self.table.len() - 1
            });
            self.body.extend((index as i16).to_le_bytes());
        }

        fn open(&mut self, name: &str, attributes: &[(&str, Value)], children: usize) {
            self.name(name);
            self.body.push(attributes.len() as u8);
            for (key, value) in attributes {
                self.name(key);
                match value {
                    Value::Bool(value) => self.body.extend([0, u8::from(*value)]),
                    Value::Int(value) => {
                        self.body.push(3);
                        self.body.extend(value.to_le_bytes());
                    }
                    Value::Float(value) => {
                        self.body.push(4);
                        self.body.extend(value.to_le_bytes());
                    }
                    Value::Text(text) => {
                        self.body.push(6);
                        Writer::string(&mut self.body, text);
                    }
                }
            }
            self.body.extend((children as i16).to_le_bytes());
        }
    }

    struct Placed {
        name: &'static str,
        attributes: Vec<(&'static str, Value)>,
        nodes: Vec<(i32, i32)>,
    }

    /// An entity at a position relative to the room.
    fn placed(name: &'static str, x: i32, y: i32) -> Placed {
        let attributes = vec![("x", Value::Int(x)), ("y", Value::Int(y))];
        Placed {
            name,
            attributes,
            nodes: vec![],
        }
    }

    impl Placed {
        fn with(mut self, key: &'static str, value: Value) -> Placed {
            self.attributes.push((key, value));
            self
        }

        fn size(self, width: i32, height: i32) -> Placed {
            self.with("width", Value::Int(width))
                .with("height", Value::Int(height))
        }

        fn nodes(mut self, nodes: &[(i32, i32)]) -> Placed {
            self.nodes = nodes.to_vec();
            self
        }
    }

    fn room(entities: &[Placed], triggers: &[Placed]) -> Room {
        static FILES: AtomicU32 = AtomicU32::new(0);
        let mut writer = Writer {
            table: vec![],
            body: vec![],
        };
        writer.open("Map", &[], 1);
        writer.open("levels", &[], 1);
        let bounds = [
            ("x", ROOM.x),
            ("y", ROOM.y),
            ("width", ROOM.width),
            ("height", 184),
        ];
        let mut attributes = vec![("name", Value::Text("lvl_a".into()))];
        attributes.extend(bounds.map(|(key, value)| (key, Value::Int(value))));
        writer.open("level", &attributes, 2);
        for (layer, list) in [("entities", entities), ("triggers", triggers)] {
            writer.open(layer, &[], list.len());
            for (id, entity) in list.iter().enumerate() {
                let mut attributes = entity.attributes.clone();
                attributes.push(("id", Value::Int(id as i32)));
                writer.open(entity.name, &attributes, entity.nodes.len());
                for (x, y) in &entity.nodes {
                    writer.open("node", &[("x", Value::Int(*x)), ("y", Value::Int(*y))], 0);
                }
            }
        }
        let mut bytes = Vec::new();
        Writer::string(&mut bytes, "CELESTE MAP");
        Writer::string(&mut bytes, "test");
        bytes.extend((writer.table.len() as i16).to_le_bytes());
        for name in &writer.table {
            Writer::string(&mut bytes, name);
        }
        bytes.extend(writer.body);

        let number = FILES.fetch_add(1, Ordering::Relaxed);
        let file = format!("strawberry-entities-{}-{number}.bin", std::process::id());
        let path = std::env::temp_dir().join(file);
        std::fs::write(&path, bytes).unwrap();
        let map = maps::load(&path);
        std::fs::remove_file(&path).unwrap();
        map.unwrap().rooms.remove(0)
    }

    fn save() -> SaveData {
        let names = TheoSisterNames {
            usual: "A",
            alternate: "B",
        };
        let mut save = SaveData::new("Test", names);
        let map = MapFacts {
            start_level: "a",
            strawberries: 0,
        };
        save.begin_session(AreaKey::new(1, AreaMode::Normal), None, map)
            .unwrap();
        save
    }

    /// The test room with a floor whose top is at `y`, or without one.
    fn world(floor: Option<i32>) -> World {
        let columns = (ROOM.width / 8) as usize;
        let mut cells = vec!['0'; columns * 23];
        if let Some(y) = floor {
            cells[(y / 8) as usize * columns..].fill('1');
        }
        let tiles = RoomTiles {
            bounds: ROOM,
            columns,
            cells: &cells,
        };
        World::new(TileMap::new(&[tiles], &[]))
    }

    /// A room whose platforms are all there.
    fn settled(room: &Room, save: &SaveData, world: &mut World, train: Train) -> Entities {
        let mut entities = Entities::load(room, save, world, train);
        entities.attach(world);
        entities
    }

    fn load(entities: &[Placed], world: &mut World) -> Entities {
        settled(&room(entities, &[]), &save(), world, Train::default())
    }

    /// A player with their feet here, relative to the room, falling slowly.
    fn visitor(x: i32, y: i32) -> Visitor {
        Visitor {
            hitbox: Rect::new(ROOM.x + x - 4, y - 11, 8, 11),
            hurtbox: Rect::new(ROOM.x + x - 4, y - 11, 8, 9),
            speed: (0.0, 0.0),
            grip: Grip::Feet,
            on_ground: false,
            on_safe_ground: false,
            flies_in: false,
            dashed: false,
            dashes: 1,
            max_dashes: 1,
            stamina: MAX_STAMINA,
        }
    }

    fn grounded(x: i32, y: i32) -> Visitor {
        Visitor {
            on_ground: true,
            on_safe_ground: true,
            ..visitor(x, y)
        }
    }

    fn is_sound(effect: &Effect) -> bool {
        matches!(effect, Effect::Sound { .. })
    }

    fn silent(effects: Vec<Effect>) -> Vec<Effect> {
        effects
            .into_iter()
            .filter(|effect| !is_sound(effect))
            .collect()
    }

    /// One tick, without sounds.
    fn tick(entities: &mut Entities, world: &mut World, visitor: &Visitor) -> Vec<Effect> {
        let mut effects = entities.touch(world, visitor);
        effects.extend(entities.update(world, Some(visitor)));
        silent(effects)
    }

    /// The number of ticks until an effect passes the test, and that effect.
    fn wait_for(
        entities: &mut Entities,
        world: &mut World,
        visitor: &Visitor,
        test: impl Fn(&Effect) -> bool,
    ) -> (u32, Effect) {
        (1..2000)
            .find_map(|number| {
                let effects = tick(entities, world, visitor);
                Some((number, effects.into_iter().find(&test)?))
            })
            .expect("the effect never came")
    }

    #[test]
    fn springs_throw_the_player_their_way() {
        let mut world = world(None);
        let mut entities = load(
            &[
                placed("spring", 40, 100),
                placed("wallSpringLeft", 100, 100),
                placed("wallSpringRight", 200, 100),
                placed("spring", 260, 100).with("playerCanUse", Value::Bool(false)),
            ],
            &mut world,
        );
        let mut touch = |visitor| silent(entities.touch(&world, &visitor));

        assert_eq!(
            touch(visitor(40, 98)),
            [Effect::SuperBounce { from_y: 94.0 }]
        );
        assert_eq!(
            touch(visitor(104, 104)),
            [Effect::SideBounce {
                direction: 1,
                from: point(426.0, 100.0)
            }]
        );
        assert_eq!(
            touch(visitor(196, 104)),
            [Effect::SideBounce {
                direction: -1,
                from: point(514.0, 100.0)
            }]
        );

        assert_eq!(
            touch(Visitor {
                speed: (0.0, -1.0),
                ..visitor(40, 98)
            }),
            []
        );
        assert_eq!(
            touch(Visitor {
                speed: (241.0, 0.0),
                ..visitor(104, 104)
            }),
            []
        );
        assert_eq!(
            touch(Visitor {
                speed: (-241.0, 0.0),
                ..visitor(104, 104)
            })
            .len(),
            1
        );
        assert_eq!(
            touch(Visitor {
                grip: Grip::Inside,
                ..visitor(40, 98)
            }),
            []
        );
        assert_eq!(touch(visitor(260, 98)), []);
    }

    #[test]
    fn spikes_only_hurt_players_moving_into_them() {
        let cases = [
            ("spikesUp", (4, 101), (0.0, -1.0), (0.0, -1.0)),
            ("spikesDown", (4, 112), (0.0, 1.0), (0.0, 1.0)),
            ("spikesLeft", (-3, 106), (-1.0, 0.0), (-1.0, 0.0)),
            ("spikesRight", (3, 106), (1.0, 0.0), (1.0, 0.0)),
        ];
        for (name, (x, y), away, direction) in cases {
            let mut world = world(None);
            let mut entities = load(&[placed(name, 100, 100).size(8, 8)], &mut world);
            let still = visitor(100 + x, y);
            let hit = [Effect::Kill { direction }];
            assert_eq!(entities.touch(&world, &still), hit, "{name}");
            let leaving = Visitor {
                speed: away,
                ..still
            };
            assert_eq!(entities.touch(&world, &leaving), [], "{name}");
        }
    }

    #[test]
    fn a_spring_saves_the_player_from_spikes_that_come_later() {
        let spring = || placed("spring", 104, 100);
        let spikes = || placed("spikesUp", 100, 100).size(8, 8);
        for (list, is_saved) in [([spring(), spikes()], true), ([spikes(), spring()], false)] {
            let mut world = world(None);
            let effects = load(&list, &mut world).touch(&world, &visitor(104, 100));
            let is_killed = effects.contains(&Effect::Kill {
                direction: (0.0, -1.0),
            });
            assert_eq!(is_killed, !is_saved);
        }
    }

    #[test]
    fn refills_come_back_unless_they_are_single_use() {
        let mut world = world(None);
        let mut entities = load(
            &[
                placed("refill", 50, 50),
                placed("refill", 150, 50)
                    .with("twoDash", Value::Bool(true))
                    .with("oneUse", Value::Bool(true)),
            ],
            &mut world,
        );
        let is_refill = |effect: &Effect| matches!(effect, Effect::Refill { .. });

        assert_eq!(tick(&mut entities, &mut world, &visitor(50, 55)), []);
        let tired = Visitor {
            stamina: 19.0,
            ..visitor(50, 55)
        };
        assert_eq!(tick(&mut entities, &mut world, &tired).len(), 3);
        let spent = Visitor {
            dashes: 0,
            ..visitor(50, 55)
        };
        // 2.5 seconds, less the tick that took it, plus the one that finds it.
        let (ticks, effect) = wait_for(&mut entities, &mut world, &spent, is_refill);
        assert_eq!((ticks, effect), (150, Effect::Refill { two_dashes: false }));

        // One dash is not enough for the double crystal.
        let effects = tick(&mut entities, &mut world, &visitor(150, 55));
        assert_eq!(effects[0], Effect::Refill { two_dashes: true });
        assert_eq!(entities.objects().len(), 1);
    }

    #[test]
    fn a_refill_sways_two_pixels_each_way_and_its_place_decides_the_start() {
        let mut world = world(None);
        let at = [placed("refill", 50, 50), placed("refill", 90, 50)];
        let mut entities = load(&at, &mut world);
        let sways = |entities: &Entities| -> Vec<f32> {
            let refills = entities.objects().iter().filter_map(|object| match object {
                Object::Refill(refill) => Some(refill.sway()),
                _ => None,
            });
            refills.collect()
        };
        let start = sways(&entities);
        assert_ne!(start[0], start[1]);
        assert_eq!(start, sways(&load(&at, &mut world)));
        // 0.6 times a second is once in 100 ticks.
        let (mut low, mut high) = (0.0_f32, 0.0_f32);
        for _ in 0..100 {
            tick(&mut entities, &mut world, &visitor(150, 55));
            low = low.min(sways(&entities)[0]);
            high = high.max(sways(&entities)[0]);
        }
        assert!((low + 2.0).abs() < 0.01 && (high - 2.0).abs() < 0.01, "{low} {high}");
        assert!((sways(&entities)[0] - start[0]).abs() < 0.001);
    }

    fn is_block_moved(effect: &Effect) -> bool {
        matches!(effect, Effect::BlockMoved { .. })
    }

    #[test]
    fn a_falling_block_hangs_longer_while_held_then_lands_for_good() {
        let list = || [placed("fallingBlock", 40, 40).size(24, 16)];
        let away = visitor(200, 40);

        // 12 ticks of shaking between the tick that starts it and the drop.
        let mut empty = world(Some(80));
        let mut entities = load(&list(), &mut empty);
        assert_eq!(tick(&mut entities, &mut empty, &grounded(50, 40)), []);
        // Too slow for a whole pixel at first: 0.14, 0.42, then 0.83.
        let (ticks, _) = wait_for(&mut entities, &mut empty, &away, is_block_moved);
        assert_eq!(ticks, 13 + 2);

        // 24 more while the player stays.
        let mut world = world(Some(80));
        let mut entities = load(&list(), &mut world);
        tick(&mut entities, &mut world, &grounded(50, 40));
        let (ticks, _) = wait_for(&mut entities, &mut world, &grounded(50, 40), is_block_moved);
        assert_eq!(ticks, 13 + 24 + 2);

        let id = entities.blocks()[0].id;
        let is_shake = |effect: &Effect| matches!(effect, Effect::Shake { .. });
        wait_for(&mut entities, &mut world, &away, is_shake);
        assert_eq!(
            world.platform(id).unwrap().rect,
            Rect::new(ROOM.x + 40, 64, 24, 16)
        );
        for _ in 0..60 {
            assert_eq!(tick(&mut entities, &mut world, &grounded(50, 64)), []);
        }
        assert!(entities.blocks()[0].is_safe());
    }

    #[test]
    fn climbing_sets_off_only_blocks_that_allow_it() {
        for climb_fall in [true, false] {
            let block = placed("fallingBlock", 40, 40).size(24, 16);
            let list = [block.with("climbFall", Value::Bool(climb_fall))];
            let mut world = world(None);
            let mut entities = load(&list, &mut world);
            let climber = Visitor {
                grip: Grip::Side(1),
                ..visitor(36, 54)
            };
            tick(&mut entities, &mut world, &climber);
            assert_eq!(entities.blocks()[0].shaking, climb_fall);
        }
    }

    #[test]
    fn fixtures_ride_their_block_and_go_away_with_it() {
        let mut world = world(None);
        let mut entities = load(
            &[
                // Listed before the block, which must not matter.
                placed("spring", 52, 40),
                placed("spikesLeft", 40, 40).size(8, 16),
                placed("spikesUp", 200, 40).size(8, 8),
                placed("fallingBlock", 40, 40).size(24, 16),
            ],
            &mut world,
        );
        // The bounce sets off the block, although nobody stands on it.
        tick(&mut entities, &mut world, &visitor(52, 38));
        let away = visitor(150, 40);
        let (_, moved) = wait_for(&mut entities, &mut world, &away, is_block_moved);
        let Effect::BlockMoved { to, .. } = moved else {
            unreachable!()
        };
        assert_eq!(to.y, 41);
        let spikes: Vec<_> = entities.spikes().map(|(_, rect)| rect.y).collect();
        assert_eq!(spikes, [41, 37]);

        for _ in 0..120 {
            tick(&mut entities, &mut world, &away);
        }
        assert!(entities.blocks().is_empty() && world.platforms().is_empty());
        assert_eq!(entities.objects().len(), 1);
    }

    #[test]
    fn fixtures_follow_platforms_that_others_move() {
        let mut world = world(None);
        let id = world.add_one_way(ROOM.x + 40, 60, 24);
        let list = [
            placed("spikesUp", 40, 60).size(8, 8),
            placed("spikesDown", 48, 65).size(8, 8),
        ];
        let mut entities = load(&list, &mut world);
        let _ = world.move_platform_exact(id, Axis::X, 10, &mut []);
        entities.update(&mut world, None);
        let spikes: Vec<_> = entities.spikes().map(|(_, rect)| rect.x - ROOM.x).collect();
        // Only spikes that point up stick to one-way platforms.
        assert_eq!(spikes, [50, 48]);
    }

    /// The map may name spikes before the crush block under them, which other
    /// code adds to the world later than this module's own blocks.
    #[test]
    fn spikes_ride_on_a_crush_block_wherever_the_map_names_it() {
        let kevin = || placed("crushBlock", 40, 60).size(24, 40);
        let spikes = || placed("spikesUp", 40, 60).size(24, 8);
        for list in [[kevin(), spikes()], [spikes(), kevin()]] {
            let room = room(&list, &[]);
            let mut world = world(None);
            let mut entities = Entities::load(&room, &save(), &mut world, Train::default());
            let hazards = crate::hazards::Hazards::load(
                &room,
                6,
                crate::save::CoreMode::None,
                &mut world,
                None,
                false,
                false,
            )
            .unwrap();
            entities.attach(&world);
            let (_, id) = hazards.blocks().next().unwrap();
            let _ = world.move_platform_exact(id, Axis::X, 9, &mut []);
            entities.follow_platforms(&world);
            let places: Vec<_> = entities.spikes().map(|(_, rect)| (rect.x - ROOM.x, rect.y)).collect();
            assert_eq!(places, [(49, 57)]);
        }
    }

    #[test]
    fn spikes_take_the_style_of_their_chapter_unless_the_map_names_one() {
        let list = [
            placed("spikesUp", 40, 60).size(24, 8),
            placed("spikesLeft", 40, 60).size(8, 40).with("type", Value::Text("outline".into())),
            placed("spikesDown", 80, 60).size(40, 8).with("type", Value::Text("tentacles".into())),
        ];
        for (area, style) in [(1, "default"), (4, "cliffside"), (6, "reflection"), (7, "outline")] {
            let mut save = save();
            save.session_mut().area.id = area;
            let entities = settled(&room(&list, &[]), &save, &mut world(None), Train::default());
            let arts: Vec<_> = entities
                .objects()
                .iter()
                .map(|object| match object {
                    Object::Fixture(Fixture { kind: FixtureKind::Spikes { art }, .. }) => art,
                    _ => panic!("only spikes were placed"),
                })
                .collect();
            let [
                SpikeArt::Tiles { style: first, picks },
                SpikeArt::Tiles { style: second, picks: more },
                SpikeArt::Tentacles(tentacles),
            ] = arts[..]
            else {
                panic!("{arts:?}")
            };
            assert_eq!((first.as_str(), second.as_str()), (style, "outline"));
            assert_eq!((picks.len(), more.len()), (3, 5));
            // They do not all look the same.
            assert!(picks.iter().any(|pick| *pick != picks[0]));
            let places: Vec<f32> = tentacles.iter().map(|it| it.along).collect();
            assert_eq!(places, [8.0, 24.0, 32.0]);
        }
    }

    #[test]
    fn hidden_fixtures_do_nothing_but_stay_with_their_platform() {
        let list = [
            placed("spikesUp", 40, 60).size(8, 8),
            placed("spring", 80, 60),
            placed("spikesUp", 200, 60).size(8, 8),
        ];
        let room = room(&list, &[]);
        let mut world = world(None);
        let id = world.add_solid(Rect::new(ROOM.x + 40, 60, 56, 16));
        let mut entities = settled(&room, &save(), &mut world, Train::default());
        let [on_spikes, on_spring] = [(44, 61), (80, 58)].map(|(x, y)| visitor(x, y));

        entities.show_fixtures(id, false);
        for player in [on_spikes, on_spring] {
            assert_eq!(entities.touch(&world, &player), []);
        }
        // Those that are fixed to something else are left alone.
        assert_eq!(entities.spikes().count(), 1);
        let shown: Vec<_> = entities
            .objects()
            .iter()
            .map(|object| matches!(object, Object::Fixture(Fixture { shown: true, .. })))
            .collect();
        assert_eq!(shown, [false, false, true]);

        // The platform comes back somewhere else.
        world.platform_mut(id).unwrap().rect.x += 8;
        entities.show_fixtures(id, true);
        let [on_spikes, on_spring] = [(52, 61), (88, 58)].map(|(x, y)| visitor(x, y));
        assert!(matches!(
            entities.touch(&world, &on_spikes)[..],
            [Effect::Kill { .. }]
        ));
        assert_eq!(
            silent(entities.touch(&world, &on_spring)),
            [
                Effect::SuperBounce { from_y: 54.0 },
                Effect::SpringBounced {
                    platform: id,
                    direction: Direction::Up
                }
            ]
        );

        entities.show_fixtures(id, false);
        world.remove(id);
        entities.update(&mut world, None);
        assert_eq!(entities.objects().len(), 1);
    }

    #[test]
    fn a_spring_recoils_and_comes_to_rest() {
        let mut world = world(None);
        let mut entities = load(&[placed("spring", 40, 100)], &mut world);
        let look = |entities: &Entities| {
            let spring = entities.springs().next().unwrap();
            (spring.spring_frame(), spring.spring_stretch())
        };
        assert_eq!(look(&entities), (0, 1.0));

        // The player and the hook set off the same thing.
        let mut thrown = entities.clone();
        thrown.touch(&world, &visitor(40, 98));
        assert_eq!(entities.spring_bounced(0), None);
        let mut looks = Vec::new();
        for _ in 0..70 {
            assert_eq!(look(&entities), look(&thrown));
            looks.push(look(&entities));
            entities.update(&mut world, None);
            thrown.update(&mut world, None);
        }
        assert_eq!(looks[0], (0, 1.2));
        // Half a wobble takes an eighth of a second.
        assert!((0.82..0.84).contains(&looks[7].1), "{}", looks[7].1);
        let mut frames: Vec<_> = looks.iter().map(|(frame, _)| *frame).collect();
        let time_at = |frame| frames.iter().filter(|other| **other == frame).count();
        assert!((37..=38).contains(&time_at(2)), "{frames:?}");
        frames.dedup();
        assert_eq!(frames, [0, 1, 2, 3, 4, 5, 0]);
        assert_eq!(looks[69], (0, 1.0));

        // A second bounce starts it over.
        entities.spring_bounced(0);
        for _ in 0..20 {
            entities.update(&mut world, None);
        }
        assert_eq!(look(&entities).0, 2);
        entities.spring_bounced(0);
        assert_eq!(look(&entities), (0, 1.2));
    }

    #[test]
    fn the_hook_counts_shown_springs_only() {
        let mut world = world(None);
        let platform = world.add_solid(Rect::new(ROOM.x + 32, 100, 16, 8));
        let mut entities = load(
            &[
                placed("refill", 200, 20),
                placed("spring", 40, 100),
                placed("spikesUp", 80, 100).size(8, 0),
                placed("spring", 120, 100).with("playerCanUse", Value::Bool(false)),
            ],
            &mut world,
        );
        assert_eq!(entities.spring_bounced(0), Some(platform));
        assert_eq!(entities.spring_bounced(1), None);
        for _ in 0..20 {
            entities.update(&mut world, None);
        }
        entities.show_fixtures(platform, false);
        let left: Vec<_> = entities.springs().map(|spring| spring.rect.x).collect();
        assert_eq!(left, [ROOM.x + 112]);
        assert_eq!(entities.spring_bounced(0), None);

        // It comes back at rest.
        entities.show_fixtures(platform, true);
        let frames: Vec<_> = entities.springs().map(Fixture::spring_frame).collect();
        assert_eq!(frames, [0, 0]);
    }

    /// Run with `CELESTE_MAPS=<game>/Content/Maps` and `--ignored --nocapture`.
    #[test]
    #[ignore = "needs the maps of a Celeste install"]
    fn fixtures_on_the_core_bounce_blocks_hide_and_come_back() {
        let directory = std::env::var_os("CELESTE_MAPS").expect("CELESTE_MAPS is not set");
        let directory = std::path::Path::new(&directory);
        let (mut blocks, mut spikes, mut springs) = (0, 0, 0);
        for name in ["9-Core", "9H-Core", "9X-Core"] {
            let map = maps::load(&directory.join(name).with_extension("bin")).unwrap();
            for room in &map.rooms {
                let mut world = World::default();
                let ids: Vec<_> = areas(room, &room.entities, "bounceBlock")
                    .into_iter()
                    .map(|rect| world.add_solid(rect))
                    .collect();
                blocks += ids.len();
                let mut entities = settled(room, &save(), &mut world, Train::default());
                let all_spikes = entities.spikes().count();
                for id in ids {
                    let fixtures: Vec<Fixture> = entities
                        .objects()
                        .iter()
                        .filter_map(|object| match object {
                            Object::Fixture(fixture) => Some(fixture),
                            Object::Refill(_) => None,
                        })
                        .filter(|fixture| fixture.platform.is_some_and(|(held, ..)| held == id))
                        .cloned()
                        .collect();
                    // Every fixture alone, met by a player it must act on.
                    let reacts = |entities: &Entities, fixture: &Fixture| {
                        let mut alone = entities.clone();
                        alone.objects.retain(|object| {
                            matches!(object, Object::Fixture(other) if other.rect == fixture.rect)
                        });
                        let mut player = visitor(0, 0);
                        player.hurtbox = fixture.rect;
                        player.hitbox = fixture.rect;
                        !silent(alone.touch(&world, &player)).is_empty()
                    };
                    let count = fixtures
                        .iter()
                        .filter(|fixture| matches!(fixture.kind, FixtureKind::Spikes { .. }))
                        .count();
                    spikes += count;
                    springs += fixtures.len() - count;

                    for (shown, left) in [(false, all_spikes - count), (true, all_spikes)] {
                        entities.show_fixtures(id, shown);
                        assert_eq!(entities.spikes().count(), left, "{name} {}", room.name);
                        for fixture in &fixtures {
                            let reacted = reacts(&entities, fixture);
                            assert_eq!(reacted, shown, "{name} {}: {fixture:?}", room.name);
                        }
                    }
                }
            }
        }
        println!("{blocks} bounce blocks hold {spikes} spikes and {springs} springs");
        assert!(blocks > 0 && spikes + springs > 0);
    }

    fn is_collected(effect: &Effect) -> bool {
        matches!(effect, Effect::StrawberryCollected { .. })
    }

    #[test]
    fn points_follow_the_collect_sprite_and_keep_playing_across_rooms() {
        let mut first = world(Some(160));
        let mut entities = load(&[placed("strawberry", 50, 100)], &mut first);
        tick(&mut entities, &mut first, &visitor(50, 105));
        wait_for(&mut entities, &mut first, &grounded(50, 160), is_collected);
        let mut next = world(None);
        let mut entities =
            settled(&room(&[], &[]), &save(), &mut next, entities.into_train());
        let camera = point(320.0, 0.0);
        let mut clock = 0.0;
        for turn in 1..=21 {
            clock += DELTA;
            entities.transition_berries();
            assert_eq!(entities.update_points(clock, camera), 0);
            assert_eq!(entities.points.len(), usize::from(turn == 21));
        }
        assert_eq!(entities.points[0].frame, 0);
        let glow = |entities: &Entities| entities.score_glows().next().map(|it| it.1);
        assert!(glow(&entities).is_some_and(|glow| glow > 0.9));
        entities.finish_transition();
        let mut entities =
            settled(&room(&[], &[]), &save(), &mut next, entities.into_train());
        let mut emissions = Vec::new();
        for turn in 1..=87 {
            clock += DELTA;
            if entities.update_points(clock, camera) == 6 {
                emissions.push(turn);
            }
        }
        assert_eq!(emissions, [59, 62, 66, 69, 73, 77, 80, 84, 87]);
        assert!(entities.points.is_empty());
    }

    #[test]
    fn points_use_combo_clips_and_replace_only_nearby_scores() {
        let mut entities = load(&[], &mut world(None));
        let camera = point(0.0, 0.0);
        for (x, combo, moon) in [
            (16.0, 0, false),
            (32.0, 2, false),
            (49.0, 7, false),
            (90.0, 1, true),
        ] {
            entities
                .pending_points
                .push(StrawberryPoints::new(point(x, 8.0), combo, moon));
        }
        entities.update_points(0.0, camera);
        let clips: Vec<_> = entities
            .points
            .iter()
            .map(|p| (p.delay, p.frames))
            .collect();
        assert_eq!(clips, [(0.07, 17), (0.07, 18), (0.1, 15)]);
        entities.update_points(DELTA, point(50.5, 2.5));
        assert_eq!(entities.points[0].position, point(58.0, 10.0));
    }

    #[test]
    fn refill_glow_uses_scene_time_and_excludes_respawn_and_pickup() {
        let mut world = world(None);
        let mut entities = load(&[placed("refill", 50, 100)], &mut world);
        let mut sky = crate::summit::Sky::default();
        sky.begin_tick(0.1, DELTA / 2.0, false);
        let mut expected = sky.random.clone();
        sky.consume(sky.refill_glow(entities.objects()));
        for _ in 0..6 {
            expected.next();
        }
        assert_eq!(sky.random.next(), expected.next());
        let Object::Refill(crystal) = &mut entities.objects[0] else {
            unreachable!()
        };
        crystal.respawn_timer = DELTA;
        entities.before_player();
        sky.consume(sky.refill_glow(entities.objects()));
        assert_eq!(sky.random.next(), expected.next());
        entities.update(&mut world, None);
        let mut player = visitor(50, 105);
        player.dashes = 0;
        entities.touch(&world, &player);
        sky.consume(sky.refill_glow(entities.objects()));
        assert_eq!(sky.random.next(), expected.next());
    }

    #[test]
    fn berry_glow_starts_on_touch_and_stops_on_collection() {
        let mut world = world(Some(160));
        let mut entities = load(&[placed("strawberry", 50, 100)], &mut world);
        assert_eq!(entities.particle_draws(true, false), 0);
        tick(&mut entities, &mut world, &visitor(50, 105));
        assert_eq!(entities.particle_draws(true, false), 6);
        assert_eq!(entities.particle_draws(false, false), 0);
        wait_for(&mut entities, &mut world, &grounded(50, 160), is_collected);
        assert_eq!(entities.particle_draws(true, false), 0);
    }

    #[test]
    fn falling_dust_samples_the_ceiling_and_floor_separately() {
        let mut world = world(Some(80));
        world.add_solid(Rect::new(ROOM.x + 40, 32, 8, 8));
        let mut entities = load(&[placed("fallingBlock", 40, 40).size(16, 16)], &mut world);
        tick(&mut entities, &mut world, &grounded(52, 40));
        assert_eq!(entities.particle_draws(false, true), 2);
        let mut bursts = Vec::new();
        for _ in 0..90 {
            tick(&mut entities, &mut world, &visitor(200, 40));
            let draws = entities.particle_draws(false, false);
            if draws > 0 {
                bursts.push(draws);
            }
        }
        // Four columns release light dust, two touch the ceiling, all four land.
        assert_eq!(bursts, [4 * 12 + 2 * 18, 4 * 18]);
    }

    #[test]
    fn a_strawberry_is_collected_on_safe_ground_only() {
        let mut world = world(Some(160));
        let mut entities = load(&[placed("strawberry", 50, 100)], &mut world);
        let id = EntityId::new("a", 0);
        assert_eq!(
            tick(&mut entities, &mut world, &visitor(50, 105)),
            [Effect::StrawberryTouched {
                id: id.clone(),
                golden: false
            }]
        );
        for _ in 0..100 {
            assert_eq!(tick(&mut entities, &mut world, &visitor(50, 105)), []);
        }
        let (ticks, effect) = wait_for(&mut entities, &mut world, &grounded(50, 160), is_collected);
        // More than 0.15 seconds, which 9 ticks just about reach.
        assert!((9..=10).contains(&ticks), "{ticks}");
        assert!(
            matches!(effect, Effect::StrawberryCollected { id: got, combo: 0, .. } if got == id)
        );
        for _ in 0..30 {
            tick(&mut entities, &mut world, &grounded(50, 160));
        }
        assert_eq!(entities.strawberries().count(), 0);
    }

    #[test]
    fn a_loose_block_is_not_safe_ground() {
        let mut world = world(None);
        let list = [
            placed("fallingBlock", 40, 40).size(24, 16),
            placed("strawberry", 50, 35),
        ];
        let mut entities = load(&list, &mut world);
        for _ in 0..36 {
            let effects = tick(&mut entities, &mut world, &grounded(50, 40));
            assert!(!effects.iter().any(is_collected));
        }
    }

    #[test]
    fn berries_follow_into_the_next_room_and_are_collected_in_turn() {
        let mut first = world(Some(160));
        let list = [placed("strawberry", 50, 100), placed("strawberry", 60, 100)];
        let room = room(&list, &[]);
        let mut entities = settled(&room, &save(), &mut first, Train::default());
        for step in 0..100 {
            tick(&mut entities, &mut first, &visitor(50 + step, 105));
        }
        // They trail behind, the second one further.
        let x: Vec<_> = entities
            .strawberries()
            .map(|berry| berry.position.x)
            .collect();
        assert!(x[1] < x[0] && x[0] < (ROOM.x + 149) as f32, "{x:?}");

        let mut next = world(Some(160));
        let mut entities = settled(&room, &save(), &mut next, entities.into_train());
        // The room must not make new copies of berries that are being carried.
        assert_eq!(entities.strawberries().count(), 2);
        let player = grounded(150, 160);
        let (_, one) = wait_for(&mut entities, &mut next, &player, is_collected);
        let (gap, two) = wait_for(&mut entities, &mut next, &player, is_collected);
        assert!(matches!(one, Effect::StrawberryCollected { combo: 0, .. }));
        assert!(matches!(two, Effect::StrawberryCollected { combo: 1, .. }));
        // From -0.15 to 0.15 seconds, starting in the tick that took the first.
        assert_eq!(gap, 17);
    }

    #[test]
    fn a_lost_berry_goes_home_and_can_be_taken_again() {
        let mut world = world(None);
        let mut entities = load(&[placed("strawberry", 50, 100)], &mut world);
        for step in 0..100 {
            tick(&mut entities, &mut world, &visitor(50 + step, 105));
        }
        entities.lose_followers();
        for _ in 0..120 {
            entities.update(&mut world, None);
        }
        let berry = entities.strawberries().next().unwrap();
        assert_eq!(berry.position, point(370.0, 100.0));
        assert_eq!(tick(&mut entities, &mut world, &visitor(50, 105)).len(), 1);
    }

    #[test]
    fn a_dash_scares_a_winged_berry_away() {
        let mut world = world(None);
        let list = [placed("strawberry", 50, 100).with("winged", Value::Bool(true))];
        let mut entities = load(&list, &mut world);
        for _ in 0..200 {
            tick(&mut entities, &mut world, &visitor(200, 100));
            let y = entities.strawberries().next().unwrap().position.y;
            assert!((95.0..=105.0).contains(&y));
        }
        let dashing = Visitor {
            dashed: true,
            ..visitor(200, 100)
        };
        tick(&mut entities, &mut world, &dashing);
        for _ in 0..120 {
            tick(&mut entities, &mut world, &visitor(200, 100));
        }
        assert_eq!(entities.strawberries().count(), 0);
    }

    #[test]
    fn golden_berries_need_a_clean_run_and_a_goal() {
        let berries = [placed("goldenBerry", 50, 100)];
        let goal = [placed("goldenBerryCollectTrigger", 200, 0).size(100, 180)];
        let room = room(&berries, &goal);
        let mut world = world(Some(160));
        let mut save = save();
        let count = |save: &SaveData, world: &mut World| {
            settled(&room, save, world, Train::default())
                .strawberries()
                .count()
        };
        assert_eq!(count(&save, &mut world), 0);
        save.cheat_mode = true;
        assert_eq!(count(&save, &mut world), 1);
        save.session_mut().deaths = 1;
        assert_eq!(count(&save, &mut world), 0);
        save.session_mut().deaths = 0;

        let mut entities = settled(&room, &save, &mut world, Train::default());
        tick(&mut entities, &mut world, &visitor(50, 105));
        assert_eq!(entities.golden_berry(), Some(&EntityId::new("a", 0)));
        for _ in 0..100 {
            assert_eq!(tick(&mut entities, &mut world, &grounded(50, 160)), []);
        }
        // In the air is fine, as long as it is inside the goal.
        wait_for(&mut entities, &mut world, &visitor(250, 100), is_collected);
    }

    #[test]
    fn seeds_are_lost_on_the_ground_and_become_a_berry_together() {
        let mut world = world(Some(160));
        let list = [placed("strawberry", 200, 50).nodes(&[(50, 100), (80, 100)])];
        let mut entities = load(&list, &mut world);
        let is_gathered = |effect: &Effect| matches!(effect, Effect::SeedsGathered { .. });
        assert_eq!(tick(&mut entities, &mut world, &visitor(200, 55)), []);
        assert!(!entities.is_seed_held());

        // Dying drops it at once.
        tick(&mut entities, &mut world, &visitor(50, 105));
        assert!(entities.is_seed_held());
        let mut dead = entities.clone();
        dead.lose_followers();
        assert!(!dead.is_seed_held());

        // So does standing, but only after 0.25 and then 0.15 seconds.
        let held = (0..60)
            .take_while(|_| {
                tick(&mut entities, &mut world, &grounded(150, 160));
                entities.is_seed_held()
            })
            .count();
        assert!((22..=26).contains(&held), "{held}");
        for _ in held..60 {
            tick(&mut entities, &mut world, &grounded(150, 160));
            assert!(!entities.is_seed_held());
        }
        // The first one went home, so the second is not enough.
        assert!(
            !tick(&mut entities, &mut world, &visitor(80, 105))
                .iter()
                .any(is_gathered)
        );
        assert!(
            tick(&mut entities, &mut world, &visitor(50, 105))
                .iter()
                .any(is_gathered)
        );
        assert!(entities.gathering().is_some() && !entities.is_frozen());

        let is_flag = |effect: &Effect| matches!(effect, Effect::SetFlag(_));
        let away = visitor(300, 100);
        // They can no longer be lost. The game stops 22 ticks after the scene
        // starts, and the seeds are gone two ticks before the berry is there.
        entities.lose_followers();
        let mut skipped = entities.clone();
        let mut frozen_at = None;
        for number in 1..=306 {
            tick(&mut entities, &mut world, &away);
            assert!(entities.is_seed_held());
            if entities.is_frozen() {
                frozen_at.get_or_insert(number);
            }
        }
        assert_eq!(frozen_at, Some(23));
        let (ticks, effect) = wait_for(&mut entities, &mut world, &away, is_flag);
        assert_eq!(ticks, 3);
        assert!(!entities.is_seed_held() && entities.is_frozen());
        assert_eq!(effect, Effect::SetFlag("collected_seeds_of_a:0".into()));
        // The camera was not given, so it does not have to go back.
        for left in (0..34).rev() {
            assert!(entities.is_frozen());
            tick(&mut entities, &mut world, &away);
            assert_eq!(entities.gathering().is_some(), left > 0);
        }
        assert!(!entities.is_frozen());
        assert_eq!(tick(&mut entities, &mut world, &visitor(200, 55)).len(), 1);

        assert_eq!(skipped.skip_gathering(), [effect]);
        assert!(skipped.gathering().is_none() && !skipped.is_seed_held());
        assert_eq!(skipped.skip_gathering(), []);
        assert_eq!(tick(&mut skipped, &mut world, &visitor(200, 55)).len(), 1);
    }

    #[test]
    fn a_new_checkpoint_lights_up_and_then_breathes() {
        let mut point = Checkpoint {
            position: point(0.0, 0.0),
            start: point(0.0, 0.0),
            background: String::new(),
            lit: false,
            triggered: false,
            shown: 0.0,
            is_old: false,
        };
        assert_eq!((point.highlight(), point.flash()), ((0, 1.0), None));
        point.lit = true;
        assert_eq!((point.highlight(), point.glow()), ((0, 1.0), 0.0));
        point.shown = 0.26;
        assert_eq!(point.highlight(), (5, 1.0));
        // The flash waits, runs once and rests.
        assert_eq!(point.flash(), Some(7));
        point.shown = 0.51;
        assert_eq!((point.highlight().0, point.flash()), (9, Some(0)));
        point.shown = 0.76;
        assert_eq!(point.flash(), Some(5));
        assert!(point.glow() > 1.0, "its light overshoots");
        point.shown = 2.5;
        assert_eq!((point.glow(), point.swell()), (1.0, 0.0));
        assert!((0.25..=0.5).contains(&point.highlight().1));
        // One from an earlier visit is calm from the start.
        point.is_old = true;
        point.shown = 0.0;
        assert_eq!((point.highlight(), point.glow()), ((9, 0.5), 1.0));
    }

    #[test]
    fn checkpoints_light_up_once() {
        let list = [placed("checkpoint", 50, 100).nodes(&[(60, 90)])];
        let blocker = [placed("checkpointBlockerTrigger", 0, 0).size(100, 180)];
        let mut world = world(None);
        let mut save = save();

        let open = room(&list, &[]);
        let mut entities = settled(&open, &save, &mut world, Train::default());
        assert_eq!(entities.checkpoints()[0].start, point(380.0, 90.0));
        let player = visitor(50, 100);
        assert_eq!(
            tick(&mut entities, &mut world, &player),
            [Effect::CheckpointReached]
        );
        assert_eq!(tick(&mut entities, &mut world, &player), []);

        let blocked = room(&list, &blocker);
        let mut entities = settled(&blocked, &save, &mut world, Train::default());
        assert_eq!(tick(&mut entities, &mut world, &player), []);

        assert!(save.reach_checkpoint());
        let mut entities = settled(&open, &save, &mut world, Train::default());
        assert!(entities.checkpoints()[0].lit);
        assert_eq!(tick(&mut entities, &mut world, &player), []);
    }

    #[test]
    fn summit_flags_move_the_respawn_to_the_nearest_spawn() {
        let list = [
            placed("player", 10, 100),
            placed("player", 90, 100),
            placed("summitcheckpoint", 100, 90).with("number", Value::Int(7)),
        ];
        let raised = |landed| Effect::SummitFlagRaised {
            number: 7,
            respawn: point(410.0, 100.0),
            landed,
        };
        let mut world = world(None);
        let mut entities = load(&list, &mut world);
        assert_eq!(tick(&mut entities, &mut world, &visitor(10, 100)), []);
        assert_eq!(tick(&mut entities, &mut world, &visitor(100, 100)), []);
        assert_eq!(
            tick(&mut entities, &mut world, &grounded(100, 100)),
            [raised(true)]
        );
        assert_eq!(tick(&mut entities, &mut world, &grounded(100, 100)), []);

        // Spawning there counts too, but not as progress.
        let mut entities = load(&list, &mut world);
        assert_eq!(
            tick(&mut entities, &mut world, &visitor(100, 100)),
            [raised(false)]
        );
    }

    /// Run with `CELESTE_MAPS=<game>/Content/Maps` and `--ignored --nocapture`.
    #[test]
    #[ignore = "needs the maps of a Celeste install"]
    fn loads_every_supported_entity_of_the_supplied_game() {
        let directory = std::env::var_os("CELESTE_MAPS").expect("CELESTE_MAPS is not set");
        let mut paths: Vec<_> = std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "bin"))
            .collect();
        paths.sort();
        assert!(!paths.is_empty(), "no maps found");
        let mut save = save();
        // Makes golden berries appear.
        save.cheat_mode = true;

        let mut listed = std::collections::BTreeMap::<String, usize>::new();
        let (mut total, mut loaded, mut fixed, mut seeds) = (0, 0, 0, 0);
        for path in paths {
            let map: Map = maps::load(&path).unwrap();
            let rooms: Vec<RoomTiles> = map
                .rooms
                .iter()
                .map(|room| RoomTiles {
                    bounds: Rect::new(
                        room.bounds.x,
                        room.bounds.y,
                        room.bounds.width,
                        room.bounds.height,
                    ),
                    columns: room.solids.width,
                    cells: &room.solids.cells,
                })
                .collect();
            // Shared by the rooms, because copying a map's terrain is slow.
            let mut world = World::new(TileMap::new(&rooms, &[]));
            for room in &map.rooms {
                total += room.entities.len();
                for entity in &room.entities {
                    if HANDLED.contains(&entity.name.as_str()) {
                        *listed.entry(entity.name.clone()).or_default() += 1;
                        let Point { x, y } = entity.position;
                        assert!(
                            entity.name.contains("erry") || (x.fract(), y.fract()) == (0.0, 0.0),
                            "{}: {entity:?} is between pixels",
                            room.name
                        );
                    }
                }
                let mut entities = settled(room, &save, &mut world, Train::default());
                loaded += entities.objects.len()
                    + entities.blocks.len()
                    + entities.berries.len()
                    + entities.checkpoints.len()
                    + entities.summit_flags.len();
                fixed += entities
                    .objects
                    .iter()
                    .filter(|object| {
                        matches!(
                            object,
                            Object::Fixture(Fixture {
                                platform: Some(_),
                                ..
                            })
                        )
                    })
                    .count();
                seeds += entities
                    .berries
                    .iter()
                    .map(|berry| berry.seeds.len())
                    .sum::<usize>();

                // Everything drops, then the room stays quiet.
                for block in &mut entities.blocks {
                    block.triggered = true;
                }
                if !entities.blocks.is_empty() {
                    for _ in 0..1200 {
                        entities.update(&mut world, None);
                    }
                }
                for block in &entities.blocks {
                    let fall = block.fall;
                    assert!(
                        matches!(fall, Fall::Settled | Fall::Resting),
                        "{} {}: block is still {fall:?}",
                        map.package,
                        room.name
                    );
                }
                for block in &entities.blocks {
                    world.remove(block.id);
                }
            }
        }
        for (name, count) in &listed {
            println!("{count:>5} {name}");
        }
        let expected: usize = listed.values().sum();
        println!("{loaded} of {total} loaded, {fixed} fixed to falling blocks, {seeds} seeds");
        assert_eq!(loaded, expected);
        assert_eq!(listed.len(), HANDLED.len());
    }

    #[test]
    fn detaching_a_train_arcs_every_berry_and_only_relinks_on_touch() {
        let mut solids = world(None);
        let berries = [placed("strawberry", 50, 100), placed("strawberry", 51, 100)];
        let mut entities = load(&berries, &mut solids);
        let here = visitor(50, 105);
        assert_eq!(tick(&mut entities, &mut solids, &here).len(), 2);
        let goal = point((ROOM.x + 150) as f32, 100.0);
        let sounds = entities.detach_strawberries(goal, true);
        assert_eq!(sounds.len(), 2);
        assert!(entities.links.is_empty());
        assert_eq!(entities.global_train().berries.len(), 2);
        assert!(entities.touch(&solids, &here).is_empty());
        for _ in 0..15 {
            entities.update(&mut solids, None);
        }
        let middle = entities.strawberries().next().unwrap().position;
        assert!((middle.x - (ROOM.x + 100) as f32).abs() < 0.01);
        assert!((middle.y - 68.0).abs() < 0.01);
        let room = room(&berries, &[]);
        let mut next = settled(&room, &save(), &mut solids, entities.into_train());
        assert!(next.links.is_empty());
        for _ in 0..30 {
            next.update(&mut solids, None);
        }
        assert!(next.strawberries().all(|berry| berry.position == goal));
        assert_eq!(tick(&mut next, &mut solids, &visitor(150, 105)).len(), 2);
        assert!(next.global_train().berries.is_empty());
        assert_eq!(next.links.len(), 2);
        next.detach_strawberries(goal, false);
        next.update(&mut solids, None);
        assert!(next.global_train().berries.is_empty());
        assert_eq!(next.into_train().berries.len(), 2);
    }

    #[test]
    fn berries_learn_of_the_ground_a_tick_late_from_who_flies_in() {
        let ticks = [false, true].map(|flies_in| {
            let mut world = world(Some(160));
            let mut entities = load(&[placed("strawberry", 50, 100)], &mut world);
            for _ in 0..60 {
                tick(&mut entities, &mut world, &visitor(50, 105));
            }
            let landed = Visitor {
                flies_in,
                ..grounded(50, 160)
            };
            wait_for(&mut entities, &mut world, &landed, is_collected).0
        });
        assert_eq!(ticks[1], ticks[0] + 1);
    }

    #[test]
    fn a_kevin_sets_off_the_falling_block_in_its_way() {
        for is_later in [false, true] {
            let mut world = world(Some(160));
            let list = [placed("fallingBlock", 40, 40).size(24, 16)];
            let mut entities = load(&list, &mut world);
            let beside = Rect::new(ROOM.x + 80, 40, 8, 8);
            assert_eq!(entities.crush(beside, &world, |_| is_later), []);
            assert!(!entities.blocks()[0].triggered);
            let area = Rect::new(ROOM.x + 60, 40, 8, 8);
            let _ = entities.crush(area, &world, |_| is_later);
            assert_eq!(entities.blocks()[0].shaking, is_later);
            let (_, effect) =
                wait_for(&mut entities, &mut world, &visitor(200, 40), is_block_moved);
            assert!(is_block_moved(&effect));
        }
    }
}
