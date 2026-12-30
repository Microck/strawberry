//! Celeste 1.4's moving platforms and the switches that control its gates.
//!
//! [`Platforms::load`] reads the real entities of a [`Room`] and adds their
//! solids to the shared [`World`]. Call it before `Entities::load`, which fixes
//! spikes and springs to those solids. Each unfrozen tick, call
//! [`Platforms::before_player`], update the player, call [`Platforms::touch`],
//! then [`Platforms::update`], which moves everything. Forward the player's
//! dash listeners and collisions to [`Platforms::dash_started`] and
//! [`Platforms::dashed_into`] during that player's update.
//!
//! Movement uses [`Player::solid_moved`] and [`Player::jump_through_moved`], so
//! riders, pushing, crushing and inherited lift speed stay in the player code.
//! Sounds, session flags, drawing and fixture visibility are returned as
//! [`Effect`]s; this module does not write a save file.

use crate::maps::{self, Point, Room};
use crate::player::{
    DELTA, DashCollision, Facing, Player, PlayerInput, Rect as PlayerRect, Solid, SolidId, State,
    Vec2, World as PlayerWorld, vec2,
};
use crate::solids::{self, Axis, PlatformId, PlatformKind, Rect, World};

/// Every map entity name that [`Platforms::load`] understands.
pub const HANDLED: [&str; 11] = [
    "movingPlatform",
    "zipMover",
    "swapBlock",
    "switchBlock",
    "crumbleBlock",
    "moveBlock",
    "touchSwitch",
    "switchGate",
    "dashSwitchH",
    "dashSwitchV",
    "templeGate",
];

const MOVE_ACCEL: f32 = 300.0;
const MOVE_SPEED: f32 = 60.0;
const MOVE_FAST_SPEED: f32 = 75.0;
const MOVE_STEER_SPEED: f32 = std::f32::consts::PI * 16.0;
const MOVE_STEER_ANGLE: f32 = std::f32::consts::FRAC_PI_4;
const MOVE_NO_STEER_TIME: f32 = 0.2;
const MOVE_CRASH_TIME: f32 = 0.15;
const MOVE_CRASH_RESET_TIME: f32 = 0.1;
const SWAP_RETURN_TIME: f32 = 0.8;
const ZIP_SHAKE_TIME: f32 = 0.1;
const GATE_SHAKE_TIME: f32 = 0.2;
const ZIP_FORWARD_TIME: f32 = 0.5;
const ZIP_BACK_TIME: f32 = 2.0;

const ZIP_WAIT_TIME: f32 = 0.5;

/// What the caller should play, record or draw. Geometry changes have already
/// happened in the [`World`] and, where applicable, to the [`Player`].
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    SwitchBurst(Vec2),
    Sound {
        event: &'static str,
        position: Vec2,
    },
    /// Play this event until stopped. Move-block and zip-mover loops belong to
    /// the platform, not to the player.
    LoopStarted {
        event: &'static str,
        object: usize,
    },
    LoopSet {
        event: &'static str,
        object: usize,
        parameter: &'static str,
        value: f32,
    },
    LoopStopped {
        event: &'static str,
        object: usize,
    },
    Shake {
        seconds: f32,
    },
    /// Set this session flag. Persistent dash switches use
    /// `dashSwitch_<room>:<entity id>`; completed touch switches use
    /// `switches_<room>` when their gate is persistent.
    SetFlag(String),
    /// Hide or show spikes, springs and other fixtures attached to a platform.
    FixturesShown {
        platform: PlatformId,
        shown: bool,
    },
    /// A move block broke into tiles at its current position, then returned to
    /// its map position without collision. Debris itself is presentation only.
    MoveBlockBroke {
        object: usize,
        from: Rect,
        home: Rect,
    },
    /// A crumble platform disappeared or returned. Its tile animation is left
    /// to the renderer; collision follows the original's timers here.
    CrumbleChanged {
        object: usize,
        present: bool,
    },
    /// A dash switch opened its nearest unclaimed temple gate, or every such
    /// gate in the room when `all_gates` is set.
    TempleGateOpening {
        gate: usize,
        immediate: bool,
    },
    /// A touch-switch gate started or finished opening.
    SwitchGateChanged {
        gate: usize,
        open: bool,
    },
}

/// The kind and public drawing state of one loaded map object.
#[derive(Clone, Debug)]
pub enum Object {
    MovingPlatform(MovingPlatform),
    ZipMover(ZipMover),
    SwapBlock(SwapBlock),
    CrumblePlatform(CrumblePlatform),
    MoveBlock(MoveBlock),
    TouchSwitch(TouchSwitch),
    SwitchGate(SwitchGate),
    DashSwitch(DashSwitch),
    TempleGate(TempleGate),
}

impl Object {
    /// The solid this object owns, if it has one. Touch switches have none.
    pub fn platform(&self) -> Option<PlatformId> {
        match self {
            Object::MovingPlatform(it) => Some(it.platform),
            Object::ZipMover(it) => Some(it.platform),
            Object::SwapBlock(it) => Some(it.platform),
            Object::CrumblePlatform(it) => Some(it.platform),
            Object::MoveBlock(it) => Some(it.platform),
            Object::SwitchGate(it) => Some(it.platform),
            Object::DashSwitch(it) => Some(it.platform),
            Object::TempleGate(it) => Some(it.platform),
            Object::TouchSwitch(_) => None,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Object::MovingPlatform(_) => "movingPlatform",
            Object::ZipMover(_) => "zipMover",
            Object::SwapBlock(_) => "swapBlock",
            Object::CrumblePlatform(_) => "crumbleBlock",
            Object::MoveBlock(_) => "moveBlock",
            Object::TouchSwitch(_) => "touchSwitch",
            Object::SwitchGate(_) => "switchGate",
            Object::DashSwitch(switch) => match switch.side {
                Direction::Left | Direction::Right => "dashSwitchH",
                Direction::Up | Direction::Down => "dashSwitchV",
            },
            Object::TempleGate(_) => "templeGate",
        }
    }
}

#[derive(Clone, Debug)]
pub struct MovingPlatform {
    pub platform: PlatformId,
    pub start: Vec2,
    pub end: Vec2,
    pub sink: f32,
    time_left: f32,
    reverse: bool,
    sink_timer: f32,
    last_sound_left: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    Normal,
    Moon,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ZipStep {
    Waiting,
    Shaking(f32),
    Forward(f32),
    ForwardWait(f32),
    Back(f32),
    BackWait(f32),
}

#[derive(Clone, Debug)]
pub struct ZipMover {
    pub platform: PlatformId,
    pub start: Vec2,
    pub target: Vec2,
    pub theme: Theme,
    pub percent: f32,
    step: ZipStep,
}

#[derive(Clone, Debug)]
pub struct SwapBlock {
    pub platform: PlatformId,
    pub start: Vec2,
    pub end: Vec2,
    pub direction: (i32, i32),
    pub theme: Theme,
    pub lerp: f32,
    pub swapping: bool,
    target: f32,
    speed: f32,
    max_forward_speed: f32,
    max_backward_speed: f32,
    return_timer: f32,
    /// Part of a particle that its trail still owes.
    trail: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum CrumbleStep {
    Waiting,
    Shaking { on_top: bool, waits_left: u32, wait: f32 },
    Held { left: f32, on_top: bool },
    Gone(f32),
}

#[derive(Clone, Debug)]
pub struct CrumblePlatform {
    pub platform: PlatformId,
    pub home: Rect,
    step: CrumbleStep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    fn vector(self) -> Vec2 {
        match self {
            Direction::Left => vec2(-1.0, 0.0),
            Direction::Right => vec2(1.0, 0.0),
            Direction::Up => vec2(0.0, -1.0),
            Direction::Down => vec2(0.0, 1.0),
        }
    }

    fn angle(self) -> f32 {
        match self {
            Direction::Right => 0.0,
            Direction::Left => std::f32::consts::PI,
            Direction::Up => -std::f32::consts::FRAC_PI_2,
            Direction::Down => std::f32::consts::FRAC_PI_2,
        }
    }

    fn steer_sign(self) -> f32 {
        match self {
            Direction::Left | Direction::Down => -1.0,
            Direction::Right | Direction::Up => 1.0,
        }
    }

    fn horizontal(self) -> bool {
        matches!(self, Direction::Left | Direction::Right)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum MoveStep {
    Idling,
    Starting(f32),
    Moving,
    Breaking(f32),
    Gone(f32),
    /// Solid again, while its pieces shake and then while they fly home.
    Reforming(f32),
    Returning(f32),
}

#[derive(Clone, Debug)]
pub struct MoveBlock {
    pub platform: PlatformId,
    pub home: Rect,
    pub direction: Direction,
    pub can_steer: bool,
    pub fast: bool,
    pub angle: f32,
    pub speed: f32,
    step: MoveStep,
    target_angle: f32,
    target_speed: f32,
    no_steer_timer: f32,
    crash_timer: f32,
    crash_reset_timer: f32,
    /// Set by a spring attached to this block, as `OnStaticMoverTrigger` does.
    triggered: bool,
    /// Part of a particle that its trail still owes.
    trail: f32,
}

impl MoveBlock {
    /// The tiles it breaks into, which lie about until it comes back.
    fn pieces(&self) -> u32 {
        (self.home.width / 8 * (self.home.height / 8)) as u32
    }

    fn is_in_pieces(&self) -> bool {
        matches!(
            self.step,
            MoveStep::Gone(_) | MoveStep::Reforming(_) | MoveStep::Returning(_)
        )
    }

    /// `MoveBlock.ActivateParticles`: a row of plain particles off each side that
    /// it has no button on, unless the player is in the way.
    fn start_draws(&self, rect: Rect, player: Option<&Player>) -> u32 {
        let free = |x, y| {
            player.is_none_or(|player| !to_player(rect.offset(x, y)).overlaps(player.hitbox()))
        };
        let vertical = !self.direction.horizontal();
        let (across, along) = ((rect.height / 2) as u32, (rect.width / 2) as u32);
        let mut count = along;
        if !self.can_steer || !vertical {
            count += across * (u32::from(free(-1, 0)) + u32::from(free(1, 0)));
        }
        if !self.can_steer || vertical {
            count += along * u32::from(free(0, -1));
        }
        count * 6
    }
}

#[derive(Clone, Debug)]
pub struct TouchSwitch {
    pub position: Vec2,
    pub activated: bool,
    pub finished: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SwitchGateStep {
    Closed,
    Waiting(f32),
    /// The icon spins up, by twice the time that passes. How fast it spins.
    Spinning(f32),
    /// A last wait at full spin.
    Settling {
        left: f32,
        rate: f32,
    },
    /// Time left of the 2 second move.
    Opening { left: f32, odd: bool },
    Open,
}

#[derive(Clone, Debug)]
pub struct SwitchGate {
    pub platform: PlatformId,
    pub start: Vec2,
    pub end: Vec2,
    pub persistent: bool,
    pub sprite: String,
    step: SwitchGateStep,
}

#[derive(Clone, Debug)]
pub struct DashSwitch {
    pub platform: PlatformId,
    pub side: Direction,
    pub persistent: bool,
    pub all_gates: bool,
    pub sprite: String,
    pub pressed: bool,
    pub flag: String,
    start: Vec2,
    pressed_target: Vec2,
    press_direction: Vec2,
    speed_y: f32,
    player_was_on: bool,
    claimed_gate: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TempleGateType {
    NearestSwitch,
    CloseBehindPlayer,
    CloseBehindPlayerAlways,
    HoldingTheo,
    TouchSwitches,
    CloseBehindPlayerAndTheo,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum TempleGateStep {
    Closed,
    /// `SwitchOpen`: two 0.2-second alarms before `Open`. `more` have yet to
    /// start. Each drops what its last tick had to spare.
    SwitchDelay { left: f32, more: u32 },
    /// `CheckTouchSwitches`: 0.5 seconds, then 0.2 seconds. The same.
    TouchDelay { left: f32, more: u32 },
    /// The same coroutine waiting for the draw animation's `lockState` to clear.
    TouchLocked,
    /// A close-behind coroutine still waiting for its condition.
    CloseBehindPlayer,
    CloseBehindPlayerAndTheo,
}

#[derive(Clone, Debug)]
pub struct TempleGate {
    pub platform: PlatformId,
    pub home: Rect,
    pub gate_type: TempleGateType,
    pub sprite: String,
    pub claimed_by_switch: bool,
    pub open: bool,
    step: TempleGateStep,
    /// Current sprite subrectangle height. This is deliberately independent
    /// of `open`, which changes only when the original calls `Open`/`Close`.
    pub draw_height: f32,
    draw_speed: f32,
    holding_wait: f32,
    /// How much longer it shakes. The original starts over each time.
    shake: f32,
    /// Whether the draw-height animation is moving. The close-behind coroutines
    /// wait for this to become false, as the original's `lockState` does.
    lock_state: bool,
}

/// Draws made by the platform coroutines, before the next sprite chooser.
/// The renderer has a separate generator. Only the level advances Calc.Random.
#[derive(Clone, Debug, Default)]
struct PlatformParticles {
    draws: u32,
    trail_interval: bool,
    spark_interval: bool,
    scrape_interval: bool,
    shake_interval: bool,
    timers: Vec<f32>,
    crumble_interval: bool,
    crumble_shakers: Vec<(f32, u32)>,
    switch_rate: f32,
    gate_finishes: Vec<GateFinish>,
    zip_arrived: bool,
}

impl PlatformParticles {
    fn start_shaking(&mut self, seconds: f32) {
        self.timers.push(seconds);
    }

    // ZipMover.ScrapeParticlesCheck samples the leading edge before MoveTo.
    // The positions are fixed, so these Dust particles omit the two XY draws.
    fn scrape_draws(world: &World, rect: Rect, from: Vec2, to: Vec2) -> u32 {
        let solid = |x, y| world.solid_at(Rect::new(x, y, 1, 1)).is_some();
        let (forward, length, sides) = if from.x == to.x && from.y != to.y {
            let down = to.y > from.y;
            let y = if down { rect.bottom() - 2 } else { rect.y + 2 };
            (down, rect.height, [solid(rect.x - 2, y), solid(rect.right() + 2, y)])
        } else if from.y == to.y && from.x != to.x {
            let right = to.x > from.x;
            let x = if right { rect.right() - 2 } else { rect.x + 2 };
            (right, rect.width, [solid(x, rect.y - 2), solid(x, rect.bottom() + 2)])
        } else {
            return 0;
        };
        let span = if forward {
            (length - 12).min(20)..length
        } else {
            4..(length - 16).max(16)
        };
        let edges = sides.into_iter().filter(|hit| *hit).count();
        (edges * span.step_by(8).count()) as u32 * 7
    }
}

/// One room's platforms, in map order. Indices in [`Effect`]s index this list.
#[derive(Clone, Debug, Default)]
pub struct Platforms {
    // Indexed by object, like the move loop. Left, right and top are independent.
    buttons: Vec<u8>,
    objects: Vec<Object>,
    effects: Vec<Effect>,
    loops: Vec<(&'static str, usize)>,
    room: Rect,
    room_name: String,
    switches_finished: bool,
    particles: PlatformParticles,
    pending_gate_openings: Vec<(usize, bool)>,
    /// Theo's position, supplied separately so existing `Input` literals keep
    /// working. `None` means no crystal is present.
    theo: Option<Vec2>,
    /// The arriving player's hitbox for the load-time close-behind check.
    player: Option<PlayerRect>,
    /// Per-object `HoldingTheo` answers, indexed like `objects`. Empty means
    /// the caller has not supplied crystal geometry yet.
    theo_nearby: Vec<bool>,
    initial_theo_nearby: bool,
    /// How long the coming tick is.
    tick: f32,
}

/// Session state needed when a room loads. Flags are borrowed, not changed.
#[derive(Clone, Copy, Default)]
pub struct Setup<'a> {
    /// Session flags, queried with the same names as Celeste.
    pub flag: Option<&'a dyn Fn(&str) -> bool>,
    /// Whether Theo is close enough to hold a `HoldingTheo` gate open. The
    /// caller can supply this each tick through [`Input::theo_nearby`].
    pub theo_nearby: bool,
}

/// Player-dependent input for one platform tick.
#[derive(Clone, Copy, Debug, Default)]
pub struct Input {
    /// Horizontal steering, -1, 0 or 1, as `Input.MoveX.Value` in Celeste.
    pub move_x: i32,
    /// Vertical steering, -1, 0 or 1, as `Input.MoveY.Value` in Celeste.
    pub move_y: i32,
    /// Whether Theo is near enough to operate a `HoldingTheo` temple gate.
    pub theo_nearby: bool,
}

impl std::fmt::Debug for Setup<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter
            .debug_struct("Setup")
            .field("flag", &self.flag.is_some())
            .field("theo_nearby", &self.theo_nearby)
            .finish()
    }
}

fn minus(a: Vec2, b: Vec2) -> Vec2 {
    vec2(a.x - b.x, a.y - b.y)
}

impl Platforms {
    /// Loads supported entities and adds their platforms to `world`.
    ///
    /// The caller should skip entities in the session's `do_not_load` set before
    /// calling this, just as for other room objects. Missing nodes and invalid
    /// enum values are ignored rather than panicking on a custom map.
    pub fn load(room: &Room, setup: Setup, world: &mut World) -> Platforms {
        let mut platforms = Platforms {
            room: rect(room.bounds),
            room_name: room.name.clone(),
            tick: DELTA,
            ..Platforms::default()
        };
        let flag = |name: &str| setup.flag.is_some_and(|flag| flag(name));
        let switches_flag = format!("switches_{}", room.name);
        platforms.switches_finished = flag(&switches_flag);
        platforms.initial_theo_nearby = setup.theo_nearby;

        for entity in &room.entities {
            if !HANDLED.contains(&entity.name.as_str()) {
                continue;
            }
            let at = world_point(room, entity.position);
            let node = entity.nodes.first().map(|node| world_point(room, *node));
            let object = match entity.name.as_str() {
                "movingPlatform" => node.map(|end| {
                    let start = at;
                    let last_sound_left = sign(start.x - end.x) > 0 || sign(start.y - end.y) > 0;
                    let platform = world.add_one_way(at.x as i32, at.y as i32, entity.width);
                    world.set_surface_sound(platform, 5);
                    Object::MovingPlatform(MovingPlatform {
                        platform,
                        start,
                        end,
                        sink: 0.0,
                        time_left: 2.0,
                        reverse: false,
                        sink_timer: 0.0,
                        last_sound_left,
                    })
                }),
                "zipMover" => node.map(|target| {
                    let platform = world.add_solid(area(at, entity.width, entity.height));
                    world.set_surface_sound(platform, 7);
                    Object::ZipMover(ZipMover {
                        platform,
                        start: at,
                        target,
                        theme: theme(entity),
                        percent: 0.0,
                        step: ZipStep::Waiting,
                    })
                }),
                "swapBlock" | "switchBlock" => node.map(|end| {
                    let distance = distance(at, end);
                    let max_forward_speed = if distance > 0.0 { 360.0 / distance } else { 0.0 };
                    Object::SwapBlock(SwapBlock {
                        platform: world.add_solid(area(at, entity.width, entity.height)),
                        start: at,
                        end,
                        direction: (sign(end.x - at.x), sign(end.y - at.y)),
                        theme: theme(entity),
                        lerp: 0.0,
                        swapping: false,
                        target: 0.0,
                        speed: 0.0,
                        max_forward_speed,
                        max_backward_speed: max_forward_speed * 0.4,
                        return_timer: 0.0,
                        trail: 0.0,
                    })
                }),
                "crumbleBlock" => Some(Object::CrumblePlatform(CrumblePlatform {
                    platform: world.add_solid(area(at, entity.width, 8)),
                    home: area(at, entity.width, 8),
                    step: CrumbleStep::Waiting,
                })),
                "moveBlock" => {
                    let direction = direction(entity.attributes.text("direction").as_deref(), Direction::Left);
                    let angle = direction.angle();
                    Some(Object::MoveBlock(MoveBlock {
                        platform: world.add_solid(area(at, entity.width, entity.height)),
                        home: area(at, entity.width, entity.height),
                        direction,
                        can_steer: entity.attributes.bool("canSteer").unwrap_or(true),
                        fast: entity.attributes.bool("fast").unwrap_or(false),
                        angle,
                        speed: 0.0,
                        step: MoveStep::Idling,
                        target_angle: angle,
                        target_speed: 0.0,
                        no_steer_timer: MOVE_NO_STEER_TIME,
                        crash_timer: MOVE_CRASH_TIME,
                        crash_reset_timer: MOVE_CRASH_RESET_TIME,
                        triggered: false,
                        trail: 0.0,
                    }))
                }
                "touchSwitch" => {
                    let finished = platforms.switches_finished;
                    Some(Object::TouchSwitch(TouchSwitch {
                        position: at,
                        activated: finished,
                        finished,
                    }))
                }
                "switchGate" => node.map(|end| {
                    let open = platforms.switches_finished;
                    let id = world.add_solid(area(at, entity.width, entity.height));
                    if open {
                        // SwitchGate.Awake uses MoveTo, not a non-collidable
                        // placement: a restored gate still blocks at its node.
                        place(world, id, end);
                    }
                    Object::SwitchGate(SwitchGate {
                        platform: id,
                        start: at,
                        end,
                        persistent: entity.attributes.bool("persistent").unwrap_or(false),
                        sprite: text(entity, "sprite", "block"),
                        step: if open { SwitchGateStep::Open } else { SwitchGateStep::Closed },
                    })
                }),
                "dashSwitchH" | "dashSwitchV" => {
                    let side = if entity.name == "dashSwitchH" {
                        if entity.attributes.bool("leftSide").unwrap_or(false) {
                            Direction::Left
                        } else {
                            Direction::Right
                        }
                    } else if entity.attributes.bool("ceiling").unwrap_or(false) {
                        Direction::Up
                    } else {
                        Direction::Down
                    };
                    let (width, height) = if side.horizontal() { (8, 16) } else { (16, 8) };
                    let id = world.add_solid(area(at, width, height));
                    let press_direction = side.vector();
                    let pressed_target = at + press_direction * 8.0;
                    let flag_name = format!("dashSwitch_{}:{}", room.name, entity.id);
                    let pressed = entity.attributes.bool("persistent").unwrap_or(false)
                        && flag(&flag_name);
                    if pressed {
                        place(world, id, minus(pressed_target, press_direction * 2.0));
                        world.platform_mut(id).expect("just added").collidable = false;
                    }
                    Some(Object::DashSwitch(DashSwitch {
                        platform: id,
                        side,
                        persistent: entity.attributes.bool("persistent").unwrap_or(false),
                        all_gates: entity.attributes.bool("allGates").unwrap_or(false),
                        sprite: text(entity, "sprite", "default"),
                        pressed,
                        flag: flag_name,
                        start: at,
                        pressed_target,
                        press_direction,
                        speed_y: 0.0,
                        player_was_on: false,
                        claimed_gate: None,
                    }))
                }
                "templeGate" => {
                    let gate_type = temple_gate_type(entity.attributes.text("type").as_deref());
                    let width = if gate_type == TempleGateType::HoldingTheo { 16 } else { 8 };
                    let home = area(at, width, entity.height);
                    let id = world.add_solid(home);
                    let mut gate = TempleGate {
                        platform: id,
                        home,
                        gate_type,
                        sprite: text(entity, "sprite", "default"),
                        claimed_by_switch: false,
                        open: false,
                        step: TempleGateStep::Closed,
                        draw_height: (entity.height.max(4)) as f32,
                        draw_speed: 200.0,
                        holding_wait: 0.2,
                        shake: 0.0,
                        lock_state: false,
                    };
                    let initially_open = match gate_type {
                        TempleGateType::CloseBehindPlayerAlways
                        | TempleGateType::CloseBehindPlayerAndTheo => true,
                        TempleGateType::HoldingTheo => platforms.initial_theo_nearby,
                        _ => false,
                    };
                    gate.step = match gate_type {
                        TempleGateType::CloseBehindPlayerAlways => {
                            TempleGateStep::CloseBehindPlayer
                        }
                        TempleGateType::CloseBehindPlayerAndTheo => {
                            TempleGateStep::CloseBehindPlayerAndTheo
                        }
                        _ => TempleGateStep::Closed,
                    };
                    if initially_open {
                        gate.start_open(world);
                    }
                    Some(Object::TempleGate(gate))
                }
                _ => None,
            };
            if let Some(object) = object {
                platforms.objects.push(object);
            }
        }

        // A switch claims the nearest gate once, in map order for equal distances.
        for index in 0..platforms.objects.len() {
            let Object::DashSwitch(switch) = &platforms.objects[index] else {
                continue;
            };
            if !switch.pressed {
                continue;
            }
            let openings = if switch.all_gates {
                temple_gate_indices(&platforms.objects)
            } else {
                let gate = nearest_unclaimed_gate(&platforms.objects, index);
                if let Some(gate) = gate {
                    if let Object::TempleGate(gate) = &mut platforms.objects[gate] {
                        gate.claimed_by_switch = true;
                    }
                }
                gate.into_iter().collect()
            };
            for gate in openings {
                let Object::TempleGate(opening) = &mut platforms.objects[gate] else {
                    continue;
                };
                opening.start_open(world);
            }
        }
        platforms
    }

    pub fn objects(&self) -> &[Object] {
        &self.objects
    }

    /// Supplies the arriving player's hitbox for `CloseBehindPlayer` gates.
    /// This must be called immediately after `load` and before the first tick;
    /// later calls do not retroactively change the gate's initial state.
    pub fn set_player_hitbox(&mut self, hitbox: Option<PlayerRect>, world: &mut World) {
        self.player = hitbox;
        for object in &mut self.objects {
            let Object::TempleGate(gate) = object else {
                continue;
            };
            if gate.gate_type != TempleGateType::CloseBehindPlayer || gate.open {
                continue;
            }
            let overlaps = hitbox.is_some_and(|player| {
                let gate = world.platform(gate.platform).expect("loaded gate").rect;
                player.x < gate.right()
                    && player.bottom() >= gate.y
                    && player.y <= gate.bottom()
            });
            if overlaps {
                gate.start_open(world);
                gate.step = TempleGateStep::CloseBehindPlayer;
            }
        }
    }

    /// Supplies the crystal position used by `CloseBehindPlayerAndTheo` gates.
    /// Call once per tick before `before_player`; pass `None` when no crystal is
    /// in the room. A missing crystal does not satisfy the close-behind check.
    pub fn set_theo_position(&mut self, position: Option<Vec2>) {
        self.theo = position;
        self.theo_nearby.clear();
    }

    /// Supplies the crystal's bottom-center position and center. The original
    /// uses the former for `CloseBehindPlayerAndTheo` and the latter for
    /// `HoldingTheo`. Pass `None` for both when no crystal is present.
    pub fn set_theo_geometry(&mut self, geometry: Option<(Vec2, Vec2)>) {
        self.theo = geometry.map(|(position, _)| position);
        self.theo_nearby = self
            .objects
            .iter()
            .map(|object| match object {
                Object::TempleGate(gate) if gate.gate_type == TempleGateType::HoldingTheo => {
                    geometry.is_none_or(|(position, center)| {
                        theo_is_near(position, center, gate.home, gate.open)
                    })
                }
                _ => false,
            })
            .collect();
    }

    /// What a spring that threw something does to the platform it is fixed to, as
    /// Celeste's `OnStaticMoverTrigger`: a move block sets off, and a moving
    /// platform sinks. Returns false for every other platform, including floating
    /// blocks, which have their own module.
    pub fn spring_bounced(&mut self, platform: PlatformId) -> bool {
        let mut objects = self.objects.iter_mut();
        match objects.find(|object| object.platform() == Some(platform)) {
            Some(Object::MoveBlock(block)) => block.triggered = true,
            Some(Object::MovingPlatform(moving)) => moving.sink_timer = 0.4,
            _ => return false,
        }
        true
    }

    /// As [`Player::set_step`], for the same ticks. In slow motion each update
    /// then covers less: moves, waits and what riders take along as lift.
    pub fn set_step(&mut self, seconds: f32) {
        self.tick = seconds;
    }

    /// TouchSwitch has depth 2000, so its spin slows before player contact.
    /// All switches finish together. Restored switches start at the idle rate.
    pub(crate) fn begin_particles(&mut self, clock: f32) {
        let delta = self.tick;
        let interval = |period| crate::runtime::calc::scene_interval(clock, delta, period);
        let particles = &mut self.particles;
        particles.trail_interval = interval(0.02);
        particles.spark_interval = interval(0.1);
        particles.scrape_interval = interval(0.03);
        particles.shake_interval = interval(0.04);
        particles.crumble_interval = interval(0.05);
        if self.switches_finished {
            if particles.switch_rate > 0.1 {
                particles.switch_rate -= 2.0 * delta;
            } else if particles.scrape_interval {
                for object in &self.objects {
                    if matches!(object, Object::TouchSwitch(_)) {
                        particles.draws += 6;
                    }
                }
            }
        }
    }

    pub(crate) fn take_draws(&mut self) -> u32 {
        std::mem::take(&mut self.particles.draws)
    }

    /// How many tiles of broken move blocks lie about.
    pub(crate) fn loose_pieces(&self) -> u32 {
        let pieces = self.objects.iter().map(|object| match object {
            Object::MoveBlock(block) if block.is_in_pieces() => block.pieces(),
            _ => 0,
        });
        pieces.sum()
    }

    pub(crate) fn take_zip_arrival(&mut self) -> bool {
        std::mem::take(&mut self.particles.zip_arrived)
    }

    /// Hands over effects that are waiting. Nothing moves here: Celeste updates
    /// entities from the highest depth to the lowest, and all of these solids
    /// lie below the player's depth of 0 (-9000 from `Platform`, -9999 for zip
    /// movers and swap blocks, -1 for move blocks), so the player goes first.
    pub fn before_player(
        &mut self,
        _world: &mut World,
        _player: Option<&mut Player>,
        _input: &PlayerInput,
        _controls: Input,
    ) -> Vec<Effect> {
        self.take_effects()
    }

    /// Activates touch switches overlapping the player's hurtbox. Floor dash
    /// switches are updated in [`Platforms::update`], as in Celeste.
    pub fn touch(&mut self, player: &Player) -> Vec<Effect> {
        let half_size = match player.state() {
            State::Dead | State::Respawn => return self.take_effects(),
            State::Fly => 15,
            _ => 8,
        };
        let hurtbox = player.hurtbox();
        let touched: Vec<usize> = self
            .objects
            .iter()
            .enumerate()
            .filter_map(|(index, object)| {
                let Object::TouchSwitch(switch) = object else {
                    return None;
                };
                let area = PlayerRect::new(
                    switch.position.x as i32 - half_size,
                    switch.position.y as i32 - half_size,
                    half_size * 2,
                    half_size * 2,
                );
                area.overlaps(hurtbox).then_some(index)
            })
            .collect();
        for index in touched {
            self.activate_touch_switch(index);
        }
        self.take_effects()
    }

    /// Runs every object, once, after the player's update. See
    /// [`Platforms::before_player`] for why none runs earlier.
    ///
    /// `player` is also whoever was alive when this tick began and has died in it.
    /// The original takes them out of the room only before the next tick, so they
    /// can still set off a zip mover or a move block. Nothing else here sees or
    /// moves them. On every later tick, and after a death between two ticks as by
    /// Retry, it must be `None`.
    pub fn update(
        &mut self,
        world: &mut World,
        player: Option<&mut Player>,
        input: &PlayerInput,
        controls: Input,
    ) -> Vec<Effect> {
        self.run(world, player, input, controls);
        // Platform.Update rolls after the coroutine starts the shake, then
        // subtracts this turn's delta. The last positive turn still rolls.
        let particles = &mut self.particles;
        if particles.shake_interval {
            particles.draws += 2 * particles.timers.len() as u32;
        }
        particles.timers.retain_mut(|timer| {
            *timer -= self.tick;
            *timer > 0.0
        });
        // ShakerList decrements first, unlike Platform.Update. The tiles
        // keep shaking after the platform loses collision.
        particles.crumble_shakers.retain_mut(|(timer, tiles)| {
            *timer -= self.tick;
            if *timer > 0.0 && particles.crumble_interval {
                particles.draws += 2 * *tiles;
            }
            *timer > 0.0
        });
        self.update_drawing();
        self.take_effects()
    }

    /// Called once all riders have taken their lift. Platform.Update clears
    /// the lift from component moves, including coroutines and tweens. Swap
    /// blocks move after that reset and keep their lift for the next turn.
    pub fn finish_moves(&self, world: &mut World) {
        for object in &self.objects {
            let id = match object {
                Object::MovingPlatform(it) => it.platform,
                Object::ZipMover(it) => it.platform,
                Object::MoveBlock(it) => it.platform,
                Object::SwitchGate(it) => it.platform,
                _ => continue,
            };
            world.platform_mut(id).expect("loaded platform").lift_speed = [0.0; 2];
        }
    }

    /// Tells swap blocks that a dash started. This is a dash listener, not a
    /// collision response: every swap block in the room hears it.
    pub fn dash_started(&mut self, _direction: Vec2) {
        for index in 0..self.objects.len() {
            let Object::SwapBlock(block) = &mut self.objects[index] else {
                continue;
            };
            block.swapping = block.lerp < 1.0;
            block.target = 1.0;
            block.return_timer = SWAP_RETURN_TIME;
            block.speed = if block.lerp >= 0.2 {
                block.max_forward_speed
            } else {
                lerp(
                    block.max_forward_speed * 0.333,
                    block.max_forward_speed,
                    block.lerp / 0.2,
                )
            };
            let event = if block.swapping {
                "event:/game/05_mirror_temple/swapblock_move"
            } else {
                "event:/game/05_mirror_temple/swapblock_move_end"
            };
            let position = midpoint(block.start, block.end);
            self.effects.push(Effect::Sound { event, position });
        }
    }

    /// For `player::World::dashed_into`. Returns `None` for unrelated solids.
    /// Dash switches always use a normal collision, even when they activate.
    ///
    /// A switch lets things through in the instant of the hit, except one in
    /// the floor. That one stays solid where it is until [`Platforms::update`]
    /// in the same tick, because it takes the player on it down with it, and
    /// they cannot be reached from inside their own update.
    pub fn dashed_into(
        &mut self,
        world: &mut World,
        id: PlatformId,
        direction: (i32, i32),
    ) -> Option<DashCollision> {
        let index = self.objects.iter().position(|object| object.platform() == Some(id))?;
        let Object::DashSwitch(switch) = &self.objects[index] else {
            return None;
        };
        let wanted = switch.press_direction;
        if !switch.pressed && direction == (sign(wanted.x), sign(wanted.y)) {
            self.press_switch(world, index);
        }
        Some(DashCollision::Normal)
    }

    /// `DashSwitch.OnDashed`. A floor switch makes its move in `run`, with
    /// whoever stands on it.
    fn press_switch(&mut self, world: &mut World, index: usize) {
        let Object::DashSwitch(switch) = &mut self.objects[index] else {
            return;
        };
        switch.pressed = true;
        let at = world.platform(switch.platform).expect("loaded switch").rect;
        if switch.side != Direction::Down {
            settle_pressed_switch(world, switch);
        }
        self.effects.push(Effect::Sound {
            event: "event:/game/05_mirror_temple/button_activate",
            position: center(at),
        });
        if switch.persistent {
            self.effects.push(Effect::SetFlag(switch.flag.clone()));
        }
        let openings = if switch.all_gates {
            temple_gate_indices(&self.objects)
        } else {
            let gate = nearest_unclaimed_gate(&self.objects, index);
            if let Some(gate) = gate {
                if let Object::TempleGate(gate) = &mut self.objects[gate] {
                    gate.claimed_by_switch = true;
                }
                if let Object::DashSwitch(switch) = &mut self.objects[index] {
                    switch.claimed_gate = Some(gate);
                }
            }
            gate.into_iter().collect()
        };
        for gate in openings {
            self.pending_gate_openings.push((gate, false));
        }
        self.apply_gate_openings(world);
    }

    /// Whether a solid refills the player's dash. All platforms in this module
    /// use the original default of true.
    pub fn refills_dash(&self, _id: PlatformId) -> bool {
        true
    }

    fn run(
        &mut self,
        world: &mut World,
        mut player: Option<&mut Player>,
        input: &PlayerInput,
        controls: Input,
    ) {
        self.apply_gate_openings(world);
        for index in 0..self.objects.len() {
            // Asked anew for each object, as one may crush the player.
            let (active, dying) = match player.as_deref_mut() {
                Some(player) if player.state() == State::Dead => (None, Some(&*player)),
                Some(player) if player.state() == State::Respawn => (None, None),
                active => (active, None),
            };
            // Standing on a floor switch with something in hand presses it.
            if let Object::DashSwitch(switch) = &self.objects[index]
                && switch.side == Direction::Down
                && !switch.pressed
                && active.as_ref().is_some_and(|player| {
                    player.holding().is_some() && player_on_top(player, world, switch.platform)
                })
            {
                self.press_switch(world, index);
            }
            let mut mover = Mover {
                world,
                player: active,
                dying,
                input,
                effects: &mut self.effects,
                particles: &mut self.particles,
                room: self.room,
                theo: self.theo,
                tick: self.tick,
            };
            match &mut self.objects[index] {
                Object::MovingPlatform(platform) => update_moving_platform(&mut mover, index, platform),
                Object::ZipMover(platform) => update_zip_mover(&mut mover, index, platform),
                Object::SwapBlock(block) => update_swap_block(&mut mover, index, block),
                Object::CrumblePlatform(platform) => {
                    update_crumble_platform(&mut mover, index, platform)
                }
                Object::MoveBlock(block) => {
                    update_move_block(&mut mover, index, block, controls);
                    if block.can_steer {
                        if self.buttons.len() <= index {
                            self.buttons.resize(index + 1, 0);
                        }
                        let rect = mover.platform(block.platform).rect;
                        let player = mover.player.as_deref().map(Player::hitbox);
                        button_sounds(
                            &mut self.buttons[index],
                            rect,
                            block.direction.horizontal(),
                            player,
                            mover.effects,
                        );
                    }
                }
                Object::TouchSwitch(_) => {}
                Object::SwitchGate(gate) => {
                    update_switch_gate(&mut mover, index, gate, self.switches_finished)
                }
                Object::DashSwitch(switch) => {
                    if switch.pressed && mover.platform(switch.platform).collidable {
                        mover.move_to(switch.platform, switch.pressed_target, None);
                        settle_pressed_switch(mover.world, switch);
                    } else if switch.side == Direction::Down && !switch.pressed {
                        let on_top = mover.player.as_ref().is_some_and(|player| {
                            player_on_top(player, mover.world, switch.platform)
                        });
                        update_floor_switch(&mut mover, switch, on_top);
                    } else {
                        mover.platform(switch.platform).lift_speed = [0.0; 2];
                    }
                }
                Object::TempleGate(gate) => {
                    let nearby = self.theo_nearby.get(index).copied();
                    update_temple_gate(
                        &mut mover,
                        index,
                        gate,
                        controls,
                        self.switches_finished,
                        nearby,
                    )
                }
            }
        }
        self.apply_gate_openings(world);
    }

    /// Turns on the touch switches that an explosion reaches. `reaches` is asked
    /// about the 16 by 16 pixels around each one, its own collider; the larger
    /// box in [`Platforms::touch`] is only for feather flight.
    pub fn blast(&mut self, reaches: impl Fn(Rect) -> bool) -> Vec<Effect> {
        for index in 0..self.objects.len() {
            if let Object::TouchSwitch(switch) = &self.objects[index] {
                let (x, y) = (switch.position.x as i32, switch.position.y as i32);
                if reaches(Rect::new(x - 8, y - 8, 16, 16)) {
                    self.activate_touch_switch(index);
                }
            }
        }
        self.take_effects()
    }

    fn activate_touch_switch(&mut self, index: usize) {
        let Object::TouchSwitch(switch) = &mut self.objects[index] else {
            return;
        };
        if switch.activated {
            return;
        }
        switch.activated = true;
        // P_FireWhite uses one angle, one size and four particle samples.
        self.particles.draws += 32 * 6;
        let position = switch.position;
        self.effects.push(Effect::SwitchBurst(position));
        self.effects.push(Effect::Sound {
            event: "event:/game/general/touchswitch_any",
            position,
        });
        if self.objects.iter().all(|object| {
            !matches!(object, Object::TouchSwitch(switch) if !switch.activated)
        }) {
            for object in &mut self.objects {
                if let Object::TouchSwitch(switch) = object {
                    switch.finished = true;
                }
            }
            self.switches_finished = true;
            self.particles.switch_rate = 4.0;
            let position = self.objects[index].touch_position();
            self.effects.push(Effect::Sound {
                event: "event:/game/general/touchswitch_last_oneshot",
                position,
            });
            self.effects.push(Effect::LoopStarted {
                event: "event:/game/general/touchswitch_last_cutoff",
                object: index,
            });
            let persistent = self.objects.iter().any(|object| {
                matches!(object, Object::SwitchGate(gate) if gate.persistent)
            });
            if persistent {
                self.effects.push(Effect::SetFlag(format!(
                    "switches_{}",
                    self.room_name
                )));
            }
        }
    }

    fn apply_gate_openings(&mut self, world: &mut World) {
        for (index, immediate) in std::mem::take(&mut self.pending_gate_openings) {
            let Some(Object::TempleGate(gate)) = self.objects.get_mut(index) else {
                continue;
            };
            gate.set_open(world, immediate, &mut self.effects, index);
        }
    }

    fn update_drawing(&mut self) {
        for object in &mut self.objects {
            let Object::TempleGate(gate) = object else {
                continue;
            };
            let height = gate.home.height.max(4) as f32;
            if gate.draw_height != height {
                gate.lock_state = true;
                gate.draw_height = approach(gate.draw_height, height, gate.draw_speed * self.tick);
            } else {
                gate.lock_state = false;
            }
        }
    }

    pub(crate) fn take_effects(&mut self) -> Vec<Effect> {
        let effects = std::mem::take(&mut self.effects);
        for effect in &effects {
            match effect {
                Effect::LoopStarted { event, object } => {
                    self.loops.push((event, *object));
                }
                Effect::LoopStopped { event, object } => {
                    self.loops.retain(|looped| *looped != (*event, *object));
                }
                _ => {}
            }
        }
        effects
    }
}

impl Object {
    fn touch_position(&self) -> Vec2 {
        match self {
            Object::TouchSwitch(switch) => switch.position,
            _ => Vec2::ZERO,
        }
    }
}

impl TempleGate {
    fn set_open(
        &mut self,
        world: &mut World,
        immediate: bool,
        effects: &mut Vec<Effect>,
        index: usize,
    ) {
        if self.open {
            return;
        }
        if immediate {
            self.start_open(world);
        } else {
            // SwitchOpen only starts the two alarms. `open` stays false until
            // Open runs, and the collider stays at its closed height meanwhile.
            self.step = TempleGateStep::SwitchDelay { left: 0.2, more: 1 };
        }
        effects.push(Effect::TempleGateOpening {
            gate: index,
            immediate,
        });
    }

    fn start_open(&mut self, world: &mut World) {
        self.open = true;
        set_gate_height(world, self.platform, 0);
        self.draw_height = 4.0;
    }

    fn open(&mut self, world: &mut World) {
        self.open = true;
        self.step = TempleGateStep::Closed;
        self.shake = GATE_SHAKE_TIME;
        self.holding_wait = 0.2;
        self.draw_speed = 200.0;
        self.draw_height = self.home.height as f32;
        set_gate_height(world, self.platform, 0);
    }

    fn set_closed(&mut self, world: &mut World) {
        self.open = false;
        self.step = TempleGateStep::Closed;
        self.shake = GATE_SHAKE_TIME;
        self.holding_wait = 0.2;
        set_gate_height(world, self.platform, self.home.height);
        self.draw_height = self.home.height.max(4) as f32;
        self.draw_speed = 300.0;
    }
}

/// Moves solids and the real player with them. The platform is made
/// non-collidable only while `Player::solid_moved` runs, as in `Traversal`.
struct Mover<'a> {
    world: &'a mut World,
    player: Option<&'a mut Player>,
    /// Whoever has died in this tick. Only [`Mover::had_rider`] asks for them.
    dying: Option<&'a Player>,
    input: &'a PlayerInput,
    effects: &'a mut Vec<Effect>,
    particles: &'a mut PlatformParticles,
    room: Rect,
    theo: Option<Vec2>,
    /// [`Platforms::set_step`].
    tick: f32,
}

impl Mover<'_> {
    /// Whether someone who has died in this tick rode the solid at `rect`. It is
    /// the part of `Solid.HasPlayerRider` that goes past a death: that asks the
    /// player, while `HasPlayerOnTop` and `HasPlayerClimbing` look for a player who
    /// is collidable, which the dead are not.
    ///
    /// Recorded from the original for move blocks and, by the time of their
    /// arrival, for zip movers.
    fn had_rider(&self, rect: Rect) -> bool {
        self.dying.is_some_and(|player| player.was_riding_solid(to_player(rect)))
    }

    fn platform(&mut self, id: PlatformId) -> &mut solids::Platform {
        self.world.platform_mut(id).expect("objects outlive their platforms")
    }

    fn exact_position(&mut self, id: PlatformId) -> Vec2 {
        let platform = self.platform(id);
        vec2(
            platform.rect.x as f32 + platform.remainder[0],
            platform.rect.y as f32 + platform.remainder[1],
        )
    }

    fn move_to(&mut self, id: PlatformId, to: Vec2, lift: Option<Vec2>) {
        let from = self.exact_position(id);
        self.move_axis(id, Axis::X, to.x - from.x, lift.map(|lift| lift.x));
        let from = self.exact_position(id);
        self.move_axis(id, Axis::Y, to.y - from.y, lift.map(|lift| lift.y));
    }

    fn move_axis(&mut self, id: PlatformId, axis: Axis, amount: f32, lift: Option<f32>) {
        let from = to_player(self.platform(id).rect);
        let lift = lift.unwrap_or(amount / self.tick);
        let crushed = self.world.move_platform(id, axis, amount, lift, &mut []);
        debug_assert!(crushed.is_empty());
        let platform = self.platform(id);
        let pixels = (platform.rect.x - from.x, platform.rect.y - from.y);
        if !platform.collidable || pixels == (0, 0) {
            return;
        }
        let kind = platform.kind;
        let lift = vec2(platform.lift_speed[0], platform.lift_speed[1]);
        platform.collidable = false;
        if let Some(player) = &mut self.player {
            let world = &mut Solids(self.world);
            match kind {
                PlatformKind::Solid => player.solid_moved(world, self.input, from, pixels, lift),
                PlatformKind::OneWay => player.jump_through_moved(world, from, pixels, lift),
            }
        }
        self.platform(id).collidable = true;
    }

    /// Moves a solid until terrain or another platform stops it, then carries
    /// the player through the same path as an unblocked move. `no_squish`
    /// applies MoveBlock's secondary-axis exception: the platform stops before
    /// it would push the player into another solid in the excepted direction.
    fn move_blocked(
        &mut self,
        id: PlatformId,
        axis: Axis,
        amount: f32,
        lift: f32,
        no_squish: bool,
    ) -> bool {
        let from = to_player(self.platform(id).rect);
        let amount = self.clip_no_squish(id, axis, amount, no_squish);
        let (_, hit) = self
            .world
            .move_platform_until_blocked(id, axis, amount, lift, &mut []);
        let platform = self.platform(id);
        let pixels = (platform.rect.x - from.x, platform.rect.y - from.y);
        if platform.collidable && pixels != (0, 0) {
            let kind = platform.kind;
            let lift = vec2(platform.lift_speed[0], platform.lift_speed[1]);
            platform.collidable = false;
            if let Some(player) = &mut self.player {
                let world = &mut Solids(self.world);
                match kind {
                    PlatformKind::Solid => player.solid_moved(world, self.input, from, pixels, lift),
                    PlatformKind::OneWay => {
                        player.jump_through_moved(world, from, pixels, lift)
                    }
                }
            }
            self.platform(id).collidable = true;
        }
        hit.is_some()
    }

    /// MoveBlock MoveHExact/MoveVExact's noSquish exception. Horizontal motion
    /// is clipped only when the player is on the side it moves towards; upward
    /// motion is clipped only when the player is above the block. Other actors
    /// and directions keep the ordinary solid push/crush behavior.
    fn clip_no_squish(&mut self, id: PlatformId, axis: Axis, amount: f32, enabled: bool) -> f32 {
        if !enabled || amount == 0.0 {
            return amount;
        }
        let rect = self.platform(id).rect;
        let remainder = self.platform(id).remainder[axis as usize];
        let Some(player) = self.player.as_deref() else {
            return amount;
        };
        let position = player.exact_position();
        let hitbox = player.hitbox();
        let excepted = match axis {
            Axis::X => {
                (amount < 0.0 && position.x < rect.x as f32)
                    || (amount > 0.0 && position.x > rect.x as f32)
            }
            Axis::Y => amount < 0.0 && position.y <= rect.y as f32,
        };
        if !excepted {
            return amount;
        }

        // The original decrements the platform's integer move while the
        // player's own box at that offset collides with a solid. Keep its
        // fractional remainder untouched, just as MoveH/MoveV does.
        let mut pixels = (amount + remainder).round_ties_even() as i32;
        let step = pixels.signum();
        while pixels != 0 {
            let at = match axis {
                Axis::X => hitbox.offset(pixels, 0),
                Axis::Y => hitbox.offset(0, pixels),
            };
            if self.world.solid_at(to_solids(at)).is_none() {
                break;
            }
            pixels -= step;
        }
        pixels as f32
    }

    /// MoveBlock.MoveCheck: try the primary move, then up to three one-pixel
    /// sidesteps in +secondary, -secondary order. A successful sidestep moves
    /// both axes by one pixel and reports no crash.
    fn move_check(&mut self, id: PlatformId, primary: Axis, amount: f32) -> bool {
        let secondary = other_axis(primary);
        if self.move_blocked(id, primary, amount, amount / self.tick, false) {
            // Steps around a corner leave the lift as it is.
            let lift = self.platform(id).lift_speed;
            let direction = match primary {
                Axis::X => (amount.signum() as i32, 0),
                Axis::Y => (0, amount.signum() as i32),
            };
            for distance in 1..=3 {
                for side in [1, -1] {
                    let offset = match primary {
                        Axis::X => (direction.0, distance * side),
                        Axis::Y => (distance * side, direction.1),
                    };
                    let rect = self.platform(id).rect.offset(offset.0, offset.1);
                    if self.world.solid_at(rect).is_none() {
                        let _ = self.move_blocked(id, secondary, (distance * side) as f32, lift[secondary as usize], false);
                        let primary_step = match primary {
                            Axis::X => direction.0,
                            Axis::Y => direction.1,
                        };
                        let _ = self.move_blocked(id, primary, primary_step as f32, lift[primary as usize], false);
                        return false;
                    }
                }
            }
            return true;
        }
        false
    }
}

fn other_axis(axis: Axis) -> Axis {
    match axis {
        Axis::X => Axis::Y,
        Axis::Y => Axis::X,
    }
}

/// Collision-only view used while a platform acts on the player. Platform
/// callbacks are deliberately left to the outer `player::World` implementation.
struct Solids<'a>(&'a World);

impl PlayerWorld for Solids<'_> {
    fn bounds(&self) -> PlayerRect {
        PlayerRect::default()
    }

    fn solid_in(&self, area: PlayerRect) -> Option<SolidId> {
        self.0.solid_at(to_solids(area)).map(|_| SolidId(0))
    }

    fn solid(&self, _id: SolidId) -> Option<Solid> {
        None
    }

    fn jump_throughs_in(&self, area: PlayerRect) -> Vec<PlayerRect> {
        self.0
            .one_ways_at(to_solids(area))
            .map(|platform| to_player(platform.rect))
            .collect()
    }
}

/// Leaves a pressed switch where it rests, 2 pixels back from its target, and
/// lets everything through it.
fn settle_pressed_switch(world: &mut World, switch: &DashSwitch) {
    let rest = minus(switch.pressed_target, switch.press_direction * 2.0);
    place(world, switch.platform, rest);
    world.platform_mut(switch.platform).expect("loaded switch").collidable = false;
}

fn update_floor_switch(mover: &mut Mover, switch: &mut DashSwitch, on_top: bool) {
    mover.platform(switch.platform).lift_speed = [0.0; 2];
    if on_top {
        if switch.speed_y < 0.0 {
            switch.speed_y = 0.0;
        }
        switch.speed_y = approach(switch.speed_y, 70.0, 200.0 * mover.tick);
    } else {
        if switch.speed_y > 0.0 {
            switch.speed_y = 0.0;
        }
        switch.speed_y = approach(switch.speed_y, -150.0, 200.0 * mover.tick);
    }
    let target = if on_top {
        switch.start.y + 2.0
    } else {
        switch.start.y
    };
    let amount = if on_top {
        switch.speed_y * mover.tick
    } else {
        -switch.speed_y * mover.tick
    };
    let current = mover.exact_position(switch.platform).y;
    mover.move_axis(
        switch.platform,
        Axis::Y,
        approach(current, target, amount) - current,
        None,
    );
    if on_top != switch.player_was_on {
        mover.effects.push(Effect::Sound {
            event: if on_top {
                "event:/game/05_mirror_temple/button_depress"
            } else {
                "event:/game/05_mirror_temple/button_return"
            },
            position: switch.start,
        });
    }
    switch.player_was_on = on_top;
}

fn update_moving_platform(mover: &mut Mover, _index: usize, platform: &mut MovingPlatform) {
    platform.time_left -= mover.tick;
    let mut percent = (platform.time_left.max(0.0) / 2.0) as f32;
    if !platform.reverse {
        percent = 1.0 - percent;
    }
    let eased = sine_in_out(percent);
    let to = lerp_point(platform.start, platform.end, eased) + vec2(0.0, platform.sink);
    mover.move_to(platform.platform, to, None);
    if platform.time_left <= 0.0 {
        platform.time_left = 2.0;
        platform.reverse = !platform.reverse;
        platform.last_sound_left = !platform.last_sound_left;
        let event = if platform.last_sound_left {
            "event:/game/03_resort/platform_horiz_left"
        } else {
            "event:/game/03_resort/platform_horiz_right"
        };
        mover.effects.push(Effect::Sound {
            event,
            position: midpoint(platform.start, platform.end),
        });
    }

    // After the move, so it shows in the next one.
    let rect = mover.platform(platform.platform).rect;
    let ridden = mover.player.as_ref().is_some_and(|player| {
        player.is_riding_jump_through(to_player(rect))
    });
    if ridden {
        platform.sink_timer = 0.2;
        platform.sink = approach(platform.sink, 3.0, 50.0 * mover.tick);
    } else if platform.sink_timer > 0.0 {
        platform.sink_timer -= mover.tick;
        platform.sink = approach(platform.sink, 3.0, 50.0 * mover.tick);
    } else {
        platform.sink = approach(platform.sink, 0.0, 20.0 * mover.tick);
    }
}

fn update_zip_mover(mover: &mut Mover, index: usize, platform: &mut ZipMover) {
    mover.platform(platform.platform).lift_speed = [0.0; 2];
    let rect = mover.platform(platform.platform).rect;
    let ridden = mover.player.as_ref().is_some_and(|player| {
        player.is_riding_solid(to_player(rect))
    }) || mover.had_rider(rect);
    // A pause that has run out leads on in the same tick to the look for a rider.
    if matches!(platform.step, ZipStep::BackWait(left) if left <= 0.0) {
        platform.step = ZipStep::Waiting;
    }
    let mut repeat = || mover.effects.push(Effect::LoopStarted {
        event: if platform.theme == Theme::Moon {
            "event:/new_content/game/10_farewell/zip_mover"
        } else {
            "event:/game/01_forsaken_city/zip_mover"
        },
        object: index,
    });
    match platform.step {
        ZipStep::Waiting => {
            if ridden {
                repeat();
                mover.particles.start_shaking(ZIP_SHAKE_TIME);
                platform.step = ZipStep::Shaking(ZIP_SHAKE_TIME);
            }
        }
        // A coroutine's wait runs down past zero, and the tick after that only
        // resumes it. `yield return null` then puts the first move a tick later.
        ZipStep::Shaking(left) => {
            if left > 0.0 {
                platform.step = ZipStep::Shaking(left - mover.tick);
            } else {
                platform.step = ZipStep::Forward(0.0);
            }
        }
        ZipStep::Forward(at) => {
            let at = approach(at, 1.0, mover.tick / ZIP_FORWARD_TIME);
            platform.percent = sine_in(at);
            let to = lerp_point(platform.start, platform.target, platform.percent);
            if mover.particles.scrape_interval {
                let from = mover.exact_position(platform.platform);
                mover.particles.draws += PlatformParticles::scrape_draws(mover.world, rect, from, to);
            }
            if mover.particles.spark_interval {
                // CreateSparks emits on both sides of both cogs.
                mover.particles.draws += 4 * 6;
            }
            mover.move_to(platform.platform, to, None);
            platform.step = if at >= 1.0 {
                mover.particles.start_shaking(0.2);
                mover.particles.zip_arrived = true;
                mover.effects.push(Effect::Shake { seconds: 0.2 });
                mover.effects.push(Effect::LoopStopped {
                    event: if platform.theme == Theme::Moon {
                        "event:/new_content/game/10_farewell/zip_mover"
                    } else {
                        "event:/game/01_forsaken_city/zip_mover"
                    },
                    object: index,
                });
                ZipStep::ForwardWait(ZIP_WAIT_TIME)
            } else {
                ZipStep::Forward(at)
            };
        }
        ZipStep::ForwardWait(left) => {
            platform.step = if left > 0.0 {
                ZipStep::ForwardWait(left - mover.tick)
            } else {
                ZipStep::Back(0.0)
            };
        }
        ZipStep::Back(at) => {
            let at = approach(at, 1.0, mover.tick / ZIP_BACK_TIME);
            platform.percent = 1.0 - sine_in(at);
            let to = lerp_point(platform.target, platform.start, sine_in(at));
            mover.move_to(platform.platform, to, None);
            platform.step = if at >= 1.0 {
                mover.effects.push(Effect::Shake { seconds: 0.2 });
                mover.particles.start_shaking(0.2);
                ZipStep::BackWait(ZIP_WAIT_TIME)
            } else {
                ZipStep::Back(at)
            };
        }
        ZipStep::BackWait(left) => {
            platform.step = ZipStep::BackWait(left - mover.tick);
        }
    }
}

fn update_swap_block(mover: &mut Mover, _index: usize, block: &mut SwapBlock) {
    mover.platform(block.platform).lift_speed = [0.0; 2];
    if block.return_timer > 0.0 {
        block.return_timer -= mover.tick;
        if block.return_timer <= 0.0 {
            block.target = 0.0;
            block.speed = 0.0;
            mover.effects.push(Effect::Sound {
                event: "event:/game/05_mirror_temple/swapblock_return",
                position: midpoint(block.start, block.end),
            });
        }
    }
    // The step is rounded once, like the original's.
    let tick = f64::from(mover.tick);
    let gather_speed = |most: f32, seconds: f32| {
        (f64::from(most) / f64::from(seconds) * tick) as f32
    };
    block.speed = if block.target == 1.0 {
        approach(
            block.speed,
            block.max_forward_speed,
            gather_speed(block.max_forward_speed, 0.2),
        )
    } else {
        approach(
            block.speed,
            block.max_backward_speed,
            gather_speed(block.max_backward_speed, 1.5),
        )
    };
    let old = block.lerp;
    block.lerp = approach(block.lerp, block.target, block.speed * mover.tick);
    if block.lerp != old {
        let mut lift = minus(block.end, block.start) * block.speed;
        if block.target == 1.0 {
            lift = minus(block.end, block.start) * block.max_forward_speed;
        }
        if block.lerp < old {
            lift = lift * -1.0;
        }
        if block.target == 1.0 && mover.particles.trail_interval {
            let rect = mover.platform(block.platform).rect;
            let width = if block.direction.0 != 0 { rect.height } else { rect.width };
            block.trail += (width as f32 / 14.0).max(2.0);
            mover.particles.draws += block.trail as u32 * 6;
            block.trail = block.trail.fract();
        }
        let to = lerp_point(block.start, block.end, block.lerp);
        mover.move_to(block.platform, to, Some(lift));
        let at = mover.exact_position(block.platform);
        if at == block.start && block.target == 0.0 {
            mover.effects.push(Effect::Sound {
                event: "event:/game/05_mirror_temple/swapblock_return_end",
                position: at,
            });
        } else if at == block.end && block.target == 1.0 {
            mover.effects.push(Effect::Sound {
                event: "event:/game/05_mirror_temple/swapblock_move_end",
                position: at,
            });
        }
    }
    if block.swapping && block.lerp >= 1.0 {
        block.swapping = false;
    }
}

fn check_crumble_trigger(mover: &mut Mover, rect: Rect) -> CrumbleStep {
    let on_top = player_on_top_value(mover, rect);
    let climbing = mover.player.as_ref().is_some_and(|player| {
        player.state() == State::Climb
            && match player.facing {
                Facing::Left => to_player(rect.offset(1, 0)).overlaps(player.hitbox()),
                Facing::Right => to_player(rect.offset(-1, 0)).overlaps(player.hitbox()),
            }
    });
    if on_top || climbing {
        let tiles = (rect.width / 8) as u32;
        mover.particles.draws += tiles * 2 * 6;
        let seconds = if on_top { 0.6 } else { 1.0 };
        mover.particles.crumble_shakers.push((seconds, tiles));
        mover.effects.push(Effect::Sound {
            event: "event:/game/general/platform_disintegrate",
            position: center(rect),
        });
        CrumbleStep::Shaking {
            on_top,
            waits_left: if on_top { 1 } else { 3 },
            wait: 0.2,
        }
    } else {
        CrumbleStep::Waiting
    }
}

fn update_crumble_platform(mover: &mut Mover, index: usize, platform: &mut CrumblePlatform) {
    mover.platform(platform.platform).lift_speed = [0.0; 2];
    let rect = mover.platform(platform.platform).rect;
    match platform.step {
        CrumbleStep::Waiting => platform.step = check_crumble_trigger(mover, rect),
        CrumbleStep::Shaking {
            on_top,
            waits_left,
            wait,
        } => {
            // As for zip movers, a wait takes one more tick to resume.
            if wait > 0.0 {
                platform.step = CrumbleStep::Shaking {
                    on_top,
                    waits_left,
                    wait: wait - mover.tick,
                };
                return;
            }
            mover.particles.draws += (rect.width / 8) as u32 * 2 * 6;
            if waits_left > 1 {
                platform.step = CrumbleStep::Shaking {
                    on_top,
                    waits_left: waits_left - 1,
                    wait: 0.2,
                };
            } else if !on_top || player_on_top_value(mover, rect) {
                platform.step = CrumbleStep::Held {
                    left: 0.4,
                    on_top,
                };
            } else {
                collapse(mover, index, platform);
            }
        }
        CrumbleStep::Held { left, on_top } => {
            let left = left - mover.tick;
            // A player who remains on top keeps the last 0.4 seconds from
            // elapsing. A climbing trigger always waits the full 0.4 seconds.
            if left > 0.0 && (!on_top || player_on_top_value(mover, rect)) {
                platform.step = CrumbleStep::Held { left, on_top };
            } else {
                collapse(mover, index, platform);
            }
        }
        CrumbleStep::Gone(left) => {
            if left > 0.0 {
                platform.step = CrumbleStep::Gone(left - mover.tick);
                return;
            }
            let player_there = mover.player.as_ref().is_some_and(|player| {
                to_player(platform.home).overlaps(player.hitbox())
            });
            if player_there || mover.world.solid_at(platform.home).is_some() {
                platform.step = CrumbleStep::Gone(0.0);
                return;
            }
            let body = mover.platform(platform.platform);
            body.rect = platform.home;
            body.remainder = [0.0; 2];
            body.collidable = true;
            mover.effects.push(Effect::FixturesShown {
                platform: platform.platform,
                shown: true,
            });
            mover.effects.push(Effect::CrumbleChanged {
                object: index,
                present: true,
            });
            mover.effects.push(Effect::Sound {
                event: "event:/game/general/platform_return",
                position: center(platform.home),
            });
            // Sequence loops back to the rider check without yielding after TileIn.
            platform.step = check_crumble_trigger(mover, platform.home);
        }
    }
}

/// Drops a crumble platform from under the player, for 2 seconds.
fn collapse(mover: &mut Mover, index: usize, platform: &mut CrumblePlatform) {
    mover.platform(platform.platform).collidable = false;
    mover.effects.push(Effect::FixturesShown {
        platform: platform.platform,
        shown: false,
    });
    mover.effects.push(Effect::CrumbleChanged {
        object: index,
        present: false,
    });
    platform.step = CrumbleStep::Gone(2.0);
}

pub(crate) fn nonsolid_sound(rect: Rect, entering: bool) -> (&'static str, Vec2) {
    let path = if entering {
        "event:/game/general/assist_nonsolid_in"
    } else {
        "event:/game/general/assist_nonsolid_out"
    };
    (path, center(rect))
}

fn button_sounds(
    previous: &mut u8,
    rect: Rect,
    horizontal: bool,
    player: Option<PlayerRect>,
    effects: &mut Vec<Effect>,
) {
    let touching = |dx, dy| player.is_some_and(|hit| to_player(rect.offset(dx, dy)).overlaps(hit));
    let now = if horizontal {
        u8::from(touching(0, -1)) << 2
    } else {
        u8::from(touching(-1, 0)) | (u8::from(touching(1, 0)) << 1)
    };
    let position = vec2(rect.x as f32, rect.y as f32);
    if now & !*previous != 0 {
        effects.push(Effect::Sound {
            event: "event:/game/04_cliffside/arrowblock_side_depress",
            position,
        });
    }
    if *previous & !now != 0 {
        effects.push(Effect::Sound {
            event: "event:/game/04_cliffside/arrowblock_side_release",
            position,
        });
    }
    *previous = now;
}

fn update_move_block(mover: &mut Mover, index: usize, block: &mut MoveBlock, controls: Input) {
    mover.platform(block.platform).lift_speed = [0.0; 2];
    let rect = mover.platform(block.platform).rect;
    // These two waits lead on in the same tick to what comes after them.
    match block.step {
        MoveStep::Starting(left) if left <= 0.0 => {
            block.target_speed = if block.fast { MOVE_FAST_SPEED } else { MOVE_SPEED };
            block.step = MoveStep::Moving;
            mover.effects.push(Effect::LoopStarted {
                event: "event:/game/04_cliffside/arrowblock_move",
                object: index,
            });
            block.no_steer_timer = MOVE_NO_STEER_TIME;
            block.crash_timer = MOVE_CRASH_TIME;
            block.crash_reset_timer = MOVE_CRASH_RESET_TIME;
        }
        MoveStep::Returning(left) if left <= 0.0 => {
            mover.effects.push(Effect::Sound {
                event: "event:/game/04_cliffside/arrowblock_reappear",
                position: center(block.home),
            });
            block.step = MoveStep::Idling;
            block.triggered = false;
            block.speed = 0.0;
            block.target_speed = 0.0;
            block.angle = block.direction.angle();
            block.target_angle = block.angle;
        }
        _ => {}
    }
    let player = mover.player.as_deref();
    let on_top = player.is_some_and(|player| to_player(rect.offset(0, -1)).overlaps(player.hitbox()));
    let climbing = player.is_some_and(|player| {
        player.state() == State::Climb
            && match player.facing {
                Facing::Left => to_player(rect.offset(1, 0)).overlaps(player.hitbox()),
                Facing::Right => to_player(rect.offset(-1, 0)).overlaps(player.hitbox()),
            }
    });
    // The dead may start it, but do not steer.
    let triggered = on_top || climbing || block.triggered || mover.had_rider(rect);
    match block.step {
        MoveStep::Idling => {
            block.triggered = false;
            if triggered {
                mover.effects.push(Effect::Sound {
                    event: "event:/game/04_cliffside/arrowblock_activate",
                    position: center(rect),
                });
                mover.particles.start_shaking(0.2);
                mover.particles.draws += block.start_draws(rect, player);
                block.step = MoveStep::Starting(0.2);
            }
        }
        MoveStep::Starting(left) => {
            block.step = MoveStep::Starting(left - mover.tick);
        }
        MoveStep::Moving => {
            if block.can_steer {
                block.target_angle = block.direction.angle();
                let has_player = if block.direction.horizontal() { on_top } else { climbing };
                if has_player && block.no_steer_timer > 0.0 {
                    block.no_steer_timer -= mover.tick;
                }
                if has_player {
                    if block.no_steer_timer <= 0.0 {
                        let steer = if block.direction.horizontal() {
                            controls.move_y
                        } else {
                            controls.move_x
                        };
                        block.target_angle = block.direction.angle()
                            + MOVE_STEER_ANGLE * block.direction.steer_sign() * steer as f32;
                    }
                } else {
                    block.no_steer_timer = MOVE_NO_STEER_TIME;
                }
            }
            if mover.particles.trail_interval {
                let width = if block.direction.horizontal() { rect.height } else { rect.width };
                block.trail += width as f32 / 32.0;
                mover.particles.draws += block.trail as u32 * 6;
                block.trail = block.trail.fract();
            }
            block.speed = approach(block.speed, block.target_speed, MOVE_ACCEL * mover.tick);
            block.angle = approach(block.angle, block.target_angle, MOVE_STEER_SPEED * mover.tick);
            let move_speed = vec2(block.angle.cos(), block.angle.sin()) * block.speed;
            let amount = move_speed * mover.tick;
            let primary = if block.direction.horizontal() { Axis::X } else { Axis::Y };
            let secondary = if block.direction.horizontal() { Axis::Y } else { Axis::X };
            let primary_amount = if primary == Axis::X { amount.x } else { amount.y };
            let secondary_amount = if secondary == Axis::X { amount.x } else { amount.y };
            let mut hit = mover.move_check(block.platform, primary, primary_amount);
            // The original checks the primary direction first, then moves the
            // steering axis through solids with MoveBlock's noSquish exception.
            let lift = secondary_amount / mover.tick;
            hit |= mover.move_blocked(block.platform, secondary, secondary_amount, lift, true);
            mover.platform(block.platform).lift_speed = [move_speed.x, move_speed.y];
            if mover.particles.scrape_interval && secondary_amount != 0.0 {
                let rect = mover.platform(block.platform).rect;
                let forward = secondary_amount > 0.0;
                mover.particles.draws += edge_scrape_draws(mover.world, rect, secondary, forward);
            }
            if block.direction == Direction::Down
                && mover.platform(block.platform).rect.y > mover.room.bottom() + 32
            {
                hit = true;
            }
            if hit {
                block.crash_reset_timer = MOVE_CRASH_RESET_TIME;
                if block.crash_timer > 0.0 {
                    block.crash_timer -= mover.tick;
                } else {
                    block.step = MoveStep::Breaking(0.2);
                    mover.particles.start_shaking(0.2);
                    block.speed = 0.0;
                    block.target_speed = 0.0;
                    block.angle = block.direction.angle();
                    block.target_angle = block.angle;
                    let position = center(mover.platform(block.platform).rect);
                    mover.effects.push(Effect::Sound {
                        event: "event:/game/04_cliffside/arrowblock_break",
                        position,
                    });
                    mover.effects.push(Effect::LoopSet {
                        event: "event:/game/04_cliffside/arrowblock_move",
                        object: index,
                        parameter: "arrow_stop",
                        value: 1.0,
                    });
                    mover.effects.push(Effect::LoopStopped {
                        event: "event:/game/04_cliffside/arrowblock_move",
                        object: index,
                    });
                }
            } else {
                if block.crash_reset_timer > 0.0 {
                    block.crash_reset_timer -= mover.tick;
                } else {
                    block.crash_timer = MOVE_CRASH_TIME;
                }
                mover.effects.push(Effect::LoopSet {
                    event: "event:/game/04_cliffside/arrowblock_move",
                    object: index,
                    parameter: "arrow_stop",
                    value: 0.0,
                });
            }
            let at = mover.platform(block.platform).rect;
            if at.x < mover.room.x
                || at.y < mover.room.y
                || at.right() > mover.room.right()
            {
                block.step = MoveStep::Breaking(0.2);
                mover.particles.start_shaking(0.2);
                block.speed = 0.0;
                block.target_speed = 0.0;
                block.angle = block.direction.angle();
                block.target_angle = block.angle;
                mover.effects.push(Effect::LoopStopped {
                    event: "event:/game/04_cliffside/arrowblock_move",
                    object: index,
                });
            }
        }
        MoveStep::Breaking(left) => {
            if left > 0.0 {
                block.step = MoveStep::Breaking(left - mover.tick);
            } else {
                let from = mover.platform(block.platform).rect;
                // A plain particle for every four pixels each way.
                mover.particles.draws += (from.width / 4 * (from.height / 4)) as u32 * 6;
                mover.effects.push(Effect::MoveBlockBroke {
                    object: index,
                    from,
                    home: block.home,
                });
                mover.effects.push(Effect::FixturesShown {
                    platform: block.platform,
                    shown: false,
                });
                let body = mover.platform(block.platform);
                // Its part of a pixel goes along, and the next ride starts with it.
                body.rect = block.home;
                body.collidable = false;
                block.step = MoveStep::Gone(2.2);
            }
        }
        MoveStep::Gone(left) => {
            if left > 0.0 {
                block.step = MoveStep::Gone(left - mover.tick);
                return;
            }
            let player_there = mover.player.as_ref().is_some_and(|player| {
                to_player(block.home).overlaps(player.hitbox())
            });
            if player_there || mover.world.solid_at(block.home).is_some() {
                block.step = MoveStep::Gone(0.0);
                return;
            }
            mover.platform(block.platform).collidable = true;
            mover.effects.push(Effect::FixturesShown {
                platform: block.platform,
                shown: true,
            });
            mover.effects.push(Effect::Sound {
                event: "event:/game/04_cliffside/arrowblock_reform_begin",
                position: center(block.home),
            });
            block.step = MoveStep::Reforming(0.2);
        }
        MoveStep::Reforming(left) => {
            // Its pieces shake, and then each picks its own way home.
            if mover.particles.crumble_interval {
                mover.particles.draws += 2 * block.pieces();
            }
            block.step = if left > 0.0 {
                MoveStep::Reforming(left - mover.tick)
            } else {
                mover.particles.draws += 2 * block.pieces();
                MoveStep::Returning(0.6)
            };
        }
        MoveStep::Returning(left) => {
            block.step = MoveStep::Returning(left - mover.tick);
        }
    }
}

/// `MoveBlock.ScrapeParticles`: dust along the edge it slides towards, wherever
/// that touches something solid. The places are fixed, which saves two draws.
fn edge_scrape_draws(world: &World, rect: Rect, axis: Axis, forward: bool) -> u32 {
    let (edge, length) = match axis {
        Axis::X if forward => (rect.right(), rect.height),
        Axis::X => (rect.x - 1, rect.height),
        Axis::Y if forward => (rect.bottom(), rect.width),
        Axis::Y => (rect.y - 1, rect.width),
    };
    let touches = |along: &i32| {
        let point = match axis {
            Axis::X => Rect::new(edge, rect.y + 4 + along, 1, 1),
            Axis::Y => Rect::new(rect.x + 4 + along, edge, 1, 1),
        };
        world.solid_at(point).is_some()
    };
    (0..length).step_by(8).filter(touches).count() as u32 * 7
}

/// SwitchGate.Sequence runs before the tween it adds. The icon can still
/// be slowing down after the two-second move has finished.
#[derive(Clone, Debug)]
struct GateFinish {
    platform: PlatformId,
    wait: Option<f32>,
    rate: f32,
}

fn gate_dust(world: &World, rect: Rect, start: Vec2, end: Vec2) -> u32 {
    let solid = |x, y| world.solid_at(Rect::new(x, y, 1, 1)).is_some();
    let mut seams = 0;
    for offset in (0..rect.height).step_by(8) {
        let y = rect.y + offset + 4;
        if end.x <= start.x && solid(rect.x - 1, y) && !solid(rect.x, y) {
            seams += 1;
        }
        if end.x >= start.x && solid(rect.right() + 1, y) && !solid(rect.right() - 1, y) {
            seams += 1;
        }
    }
    for offset in (0..rect.width).step_by(8) {
        let x = rect.x + offset + 4;
        if end.y <= start.y && solid(x, rect.y - 1) && !solid(x, rect.y) {
            seams += 1;
        }
        if end.y >= start.y && solid(x, rect.bottom() + 1) && !solid(x, rect.bottom() - 1) {
            seams += 1;
        }
    }
    seams * 2 * 7
}

fn finish_gate(mover: &mut Mover, gate: &SwitchGate) {
    let Some(index) = mover
        .particles
        .gate_finishes
        .iter()
        .position(|f| f.platform == gate.platform)
    else {
        return;
    };
    let finish = &mut mover.particles.gate_finishes[index];
    if let Some(wait) = &mut finish.wait
        && *wait > 0.0
    {
        *wait -= mover.tick;
        return;
    }
    let impact = finish.wait.take().is_some();
    if finish.rate > 0.0 {
        finish.rate -= mover.tick * 4.0;
        if !impact {
            return;
        }
    } else {
        mover.particles.gate_finishes.swap_remove(index);
    }
    let platform = mover.platform(gate.platform);
    let rect = platform.rect;
    let was = std::mem::replace(&mut platform.collidable, false);
    if impact {
        mover.particles.draws += gate_dust(mover.world, rect, gate.start, gate.end);
        mover.effects.push(Effect::Sound {
            event: "event:/game/general/touchswitch_gate_finish",
            position: vec2(rect.x as f32, rect.y as f32),
        });
        mover.particles.start_shaking(0.2);
    } else if mover
        .world
        .solid_at(Rect::new(
            rect.x + rect.width / 2,
            rect.y + rect.height / 2,
            1,
            1,
        ))
        .is_none()
    {
        mover.particles.draws += 32 * 6;
    }
    mover.platform(gate.platform).collidable = was;
}

fn update_switch_gate(
    mover: &mut Mover,
    index: usize,
    gate: &mut SwitchGate,
    switches_finished: bool,
) {
    mover.platform(gate.platform).lift_speed = [0.0; 2];
    finish_gate(mover, gate);
    match gate.step {
        SwitchGateStep::Closed => {
            if switches_finished {
                gate.step = SwitchGateStep::Waiting(0.1);
                if gate.persistent {
                    // The caller owns the room name; load records it in the
                    // effect stream when the switches complete.
                }
                mover.effects.push(Effect::SwitchGateChanged {
                    gate: index,
                    open: true,
                });
            }
        }
        SwitchGateStep::Waiting(left) => {
            if left > 0.0 {
                gate.step = SwitchGateStep::Waiting(left - mover.tick);
            } else {
                mover.effects.push(Effect::Sound {
                    event: "event:/game/general/touchswitch_gate_open",
                    position: midpoint(gate.start, gate.end),
                });
                mover.particles.start_shaking(0.5);
                gate.step = SwitchGateStep::Spinning(mover.tick * 2.0);
            }
        }
        SwitchGateStep::Spinning(rate) => {
            gate.step = if rate < 1.0 {
                SwitchGateStep::Spinning(rate + mover.tick * 2.0)
            } else {
                SwitchGateStep::Settling { left: 0.1, rate }
            };
        }
        SwitchGateStep::Settling { left, rate } => {
            gate.step = if left > 0.0 {
                SwitchGateStep::Settling {
                    left: left - mover.tick,
                    rate,
                }
            } else {
                mover.particles.gate_finishes.push(GateFinish {
                    platform: gate.platform,
                    wait: Some(1.8),
                    rate,
                });
                SwitchGateStep::Opening { left: 2.0, odd: false }
            };
        }
        SwitchGateStep::Opening { left, mut odd } => {
            let left = left - mover.tick;
            let t = 1.0 - left.max(0.0) / 2.0;
            let eased = 1.0 - (1.0 - t) * (1.0 - t) * (1.0 - t);
            mover.move_to(gate.platform, lerp_point(gate.start, gate.end, eased), None);
            if mover.particles.spark_interval {
                // SwitchGate alternates checkerboard halves, odd tiles first.
                odd = !odd;
                let rect = mover.platform(gate.platform).rect;
                let tiles = ((rect.width + 7) / 8) * ((rect.height + 7) / 8);
                let half = (tiles + i32::from(!odd)) / 2;
                mover.particles.draws += half as u32 * 6;
            }
            if left > 0.0 {
                gate.step = SwitchGateStep::Opening { left, odd };
            } else {
                gate.step = SwitchGateStep::Open;
            }
        }
        SwitchGateStep::Open => {}
    }
}

fn update_temple_gate(
    mover: &mut Mover,
    index: usize,
    gate: &mut TempleGate,
    controls: Input,
    switches_finished: bool,
    theo_nearby: Option<bool>,
) {
    mover.platform(gate.platform).lift_speed = [0.0; 2];
    let rect = mover.platform(gate.platform).rect;
    let playerpast = |margin: f32| {
        mover.player.as_ref().is_some_and(|player| {
            player.hitbox().x as f32 > rect.right() as f32 + margin
        })
    };
    let theopast = |margin: f32| {
        mover.theo.is_some_and(|theo| theo.x - 4.0 > rect.right() as f32 + margin)
    };

    if gate.shake > 0.0 {
        gate.shake -= mover.tick;
        if gate.shake > 0.0 && mover.particles.crumble_interval {
            mover.particles.draws += 2;
        }
    }
    // The last wait leads on in the same tick to the look at `lock_state`.
    if matches!(gate.step, TempleGateStep::TouchDelay { left, more: 0 } if left <= 0.0) {
        gate.step = TempleGateStep::TouchLocked;
    }
    match gate.step {
        TempleGateStep::SwitchDelay { left, more } => {
            let left = left - mover.tick;
            if left > 0.0 {
                gate.step = TempleGateStep::SwitchDelay { left, more };
            } else if more > 0 {
                gate.shake = GATE_SHAKE_TIME;
                gate.step = TempleGateStep::SwitchDelay { left: 0.2, more: more - 1 };
            } else {
                gate.open(mover.world);
                mover.effects.push(Effect::Sound {
                    event: gate_open_sound(gate),
                    position: center(gate.home),
                });
            }
        }
        TempleGateStep::TouchDelay { left, more } => {
            gate.step = if left > 0.0 {
                TempleGateStep::TouchDelay { left: left - mover.tick, more }
            } else {
                gate.shake = GATE_SHAKE_TIME;
                TempleGateStep::TouchDelay { left: 0.2, more: more - 1 }
            };
        }
        TempleGateStep::TouchLocked if !gate.lock_state => {
            gate.open(mover.world);
            mover.effects.push(Effect::Sound {
                event: gate_open_sound(gate),
                position: center(gate.home),
            });
        }
        TempleGateStep::TouchLocked => {}
        TempleGateStep::CloseBehindPlayer
            if !gate.lock_state && playerpast(4.0) =>
        {
            gate.set_closed(mover.world);
            mover.effects.push(Effect::Sound {
                event: gate_close_sound(gate),
                position: center(gate.home),
            });
        }
        TempleGateStep::CloseBehindPlayerAndTheo
            if playerpast(4.0) && !gate.lock_state && theopast(4.0) =>
        {
            gate.set_closed(mover.world);
            mover.effects.push(Effect::Sound {
                event: gate_close_sound(gate),
                position: center(gate.home),
            });
        }
        TempleGateStep::CloseBehindPlayer | TempleGateStep::CloseBehindPlayerAndTheo => {}
        TempleGateStep::Closed => {
            match gate.gate_type {
                TempleGateType::HoldingTheo => {
                    let nearby = theo_nearby.unwrap_or(controls.theo_nearby);
                    if gate.holding_wait > 0.0 {
                        gate.holding_wait -= mover.tick;
                    } else if !gate.lock_state {
                        if gate.open && !nearby {
                            gate.set_closed(mover.world);
                            mover.effects.push(Effect::Sound {
                                event: gate_close_sound(gate),
                                position: center(gate.home),
                            });
                            if let Some(player) = &mut mover.player {
                                let at = to_player(rect.offset(8, 0));
                                if at.overlaps(player.hitbox()) {
                                    player.die(Vec2::ZERO);
                                }
                            }
                        } else if !gate.open && nearby {
                            gate.open(mover.world);
                            mover.effects.push(Effect::Sound {
                                event: gate_open_sound(gate),
                                position: center(gate.home),
                            });
                        }
                    }
                }
                TempleGateType::TouchSwitches if switches_finished && !gate.open => {
                    gate.step = TempleGateStep::TouchDelay { left: 0.5, more: 1 };
                }
                _ => {}
            }
        }
    }

    let _ = index;
}

fn gate_open_sound(gate: &TempleGate) -> &'static str {
    if gate.sprite.eq_ignore_ascii_case("theo") {
        "event:/game/05_mirror_temple/gate_theo_open"
    } else {
        "event:/game/05_mirror_temple/gate_main_open"
    }
}

fn gate_close_sound(gate: &TempleGate) -> &'static str {
    if gate.sprite.eq_ignore_ascii_case("theo") {
        "event:/game/05_mirror_temple/gate_theo_close"
    } else {
        "event:/game/05_mirror_temple/gate_main_close"
    }
}

fn temple_gate_indices(objects: &[Object]) -> Vec<usize> {
    objects
        .iter()
        .enumerate()
        .filter_map(|(index, object)| {
            matches!(object, Object::TempleGate(gate) if gate.gate_type == TempleGateType::NearestSwitch)
                .then_some(index)
        })
        .collect()
}

fn nearest_unclaimed_gate(objects: &[Object], switch_index: usize) -> Option<usize> {
    let Object::DashSwitch(switch) = &objects[switch_index] else {
        return None;
    };
    let at = switch.start;
    objects
        .iter()
        .enumerate()
        .filter(|(_, object)| {
            matches!(object, Object::TempleGate(gate) if gate.gate_type == TempleGateType::NearestSwitch && !gate.claimed_by_switch)
        })
        .min_by(|(_, a), (_, b)| {
            let a = match a {
                Object::TempleGate(gate) => distance_squared(at, vec2(gate.home.x as f32, gate.home.y as f32)),
                _ => f32::INFINITY,
            };
            let b = match b {
                Object::TempleGate(gate) => distance_squared(at, vec2(gate.home.x as f32, gate.home.y as f32)),
                _ => f32::INFINITY,
            };
            a.total_cmp(&b)
        })
        .map(|(index, _)| index)
}

/// `TempleGate.TheoIsNearby`, with the gate's original 8-pixel collider
/// center. `set_theo_geometry` supplies the crystal's center separately from
/// its bottom-center position, which the close-behind coroutine uses.
fn theo_is_near(position: Vec2, center: Vec2, gate: Rect, open: bool) -> bool {
    let gate_x = gate.x as f32;
    if position.x > gate_x + 10.0 {
        return true;
    }
    let from = vec2(gate_x + 4.0, gate.y as f32 + (gate.height / 2) as f32);
    let delta = minus(from, center);
    let distance_squared = delta.x * delta.x + delta.y * delta.y;
    distance_squared < if open { 6400.0 } else { 4096.0 }
}

fn player_on_top(player: &Player, world: &World, id: PlatformId) -> bool {
    world.platform(id).is_some_and(|platform| {
        to_player(platform.rect.offset(0, -1)).overlaps(player.hitbox())
    })
}

fn player_on_top_value(mover: &Mover, rect: Rect) -> bool {
    mover.player.as_ref().is_some_and(|player| {
        to_player(rect.offset(0, -1)).overlaps(player.hitbox())
    })
}

fn set_gate_height(world: &mut World, id: PlatformId, height: i32) {
    let platform = world.platform_mut(id).expect("loaded gate");
    if height < platform.rect.height {
        platform.rect.height = height;
        platform.collidable = height > 0;
        return;
    }

    // TempleGate.SetHeight grows through MoveVExact so riders move with the
    // gate, temporarily expanding short gates to 64 pixels. It then restores Y
    // and assigns the requested height, including that temporary expansion's
    // effect on the final position.
    let at_y = platform.rect.y;
    let old_height = platform.rect.height;
    if old_height < 64 {
        platform.rect.y -= 64 - old_height;
        platform.rect.height = 64;
    }
    let difference = height - old_height;
    let _ = world.move_platform_exact(id, Axis::Y, difference, &mut []);
    let platform = world.platform_mut(id).expect("loaded gate");
    platform.rect.y = at_y;
    platform.rect.height = height;
    platform.collidable = height > 0;
}

fn place(world: &mut World, id: PlatformId, at: Vec2) {
    let platform = world.platform_mut(id).expect("loaded platform");
    platform.rect.x = at.x as i32;
    platform.rect.y = at.y as i32;
    platform.remainder = [0.0; 2];
}

fn world_point(room: &Room, point: Point) -> Vec2 {
    vec2(
        room.bounds.x as f32 + point.x,
        room.bounds.y as f32 + point.y,
    )
}

fn area(at: Vec2, width: i32, height: i32) -> Rect {
    Rect::new(at.x as i32, at.y as i32, width, height)
}

fn rect(rect: maps::Rect) -> Rect {
    Rect::new(rect.x, rect.y, rect.width, rect.height)
}

fn to_player(rect: Rect) -> PlayerRect {
    PlayerRect::new(rect.x, rect.y, rect.width, rect.height)
}

fn to_solids(rect: PlayerRect) -> Rect {
    Rect::new(rect.x, rect.y, rect.width, rect.height)
}

fn center(rect: Rect) -> Vec2 {
    vec2(
        rect.x as f32 + rect.width as f32 / 2.0,
        rect.y as f32 + rect.height as f32 / 2.0,
    )
}

fn midpoint(a: Vec2, b: Vec2) -> Vec2 {
    (a + b) * 0.5
}

fn distance(a: Vec2, b: Vec2) -> f32 {
    minus(a, b).length()
}

fn distance_squared(a: Vec2, b: Vec2) -> f32 {
    let difference = minus(a, b);
    difference.x * difference.x + difference.y * difference.y
}

fn sign(value: f32) -> i32 {
    i32::from(value > 0.0) - i32::from(value < 0.0)
}

fn approach(value: f32, target: f32, step: f32) -> f32 {
    if value > target {
        (value - step).max(target)
    } else {
        (value + step).min(target)
    }
}

fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    let (from, to) = (f64::from(from), f64::from(to));
    (from + (to - from) * f64::from(amount)) as f32
}

fn lerp_point(from: Vec2, to: Vec2, amount: f32) -> Vec2 {
    vec2(
        lerp(from.x, to.x, amount),
        lerp(from.y, to.y, amount),
    )
}

fn sine_in(at: f32) -> f32 {
    1.0 - (std::f32::consts::FRAC_PI_2 * at).cos()
}

fn sine_in_out(at: f32) -> f32 {
    0.5 - (std::f32::consts::PI * at).cos() / 2.0
}

fn text(entity: &maps::Entity, key: &str, default: &str) -> String {
    entity
        .attributes
        .text(key)
        .map_or_else(|| default.to_owned(), |text| text.into_owned())
}

fn theme(entity: &maps::Entity) -> Theme {
    if entity.attributes.text("theme").as_deref() == Some("Moon") {
        Theme::Moon
    } else {
        Theme::Normal
    }
}

fn direction(text: Option<&str>, default: Direction) -> Direction {
    match text {
        Some("Left") => Direction::Left,
        Some("Right") => Direction::Right,
        Some("Up") => Direction::Up,
        Some("Down") => Direction::Down,
        _ => default,
    }
}

fn temple_gate_type(text: Option<&str>) -> TempleGateType {
    match text {
        Some("CloseBehindPlayer") => TempleGateType::CloseBehindPlayer,
        Some("CloseBehindPlayerAlways") => TempleGateType::CloseBehindPlayerAlways,
        Some("HoldingTheo") => TempleGateType::HoldingTheo,
        Some("TouchSwitches") => TempleGateType::TouchSwitches,
        Some("CloseBehindPlayerAndTheo") => TempleGateType::CloseBehindPlayerAndTheo,
        _ => TempleGateType::NearestSwitch,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::Inventory;

    #[test]
    fn crumble_shaker_stops_before_the_rounded_last_crossing() {
        let mut bench = Bench::new(|_| Vec::new());
        bench.platforms.particles.crumble_shakers.push((0.6, 2));
        let mut clock = f32::from_bits(0x43c0_777c);
        let mut draws = 0;
        for _ in 0..35 {
            bench.platforms.begin_particles(clock);
            bench.update(DELTA, None);
            draws += bench.platforms.take_draws();
            clock += DELTA;
        }
        // 385.5 / 0.05f is just below 7710. Rounding it up spends four more draws.
        assert_eq!(draws, 11 * 4);
    }

    #[test]
    fn crumble_tiles_keep_shaking_after_the_rider_leaves() {
        let mut bench = Bench::new(|world| {
            let home = Rect::new(0, 0, 24, 8);
            vec![Object::CrumblePlatform(CrumblePlatform {
                platform: world.add_solid(home),
                home,
                step: CrumbleStep::Waiting,
            })]
        });
        let mut player = bench.rider();
        let mut clock = 0.0;
        let mut bursts = Vec::new();
        let mut shakes = Vec::new();
        for turn in 0..45 {
            clock += DELTA;
            bench.platforms.begin_particles(clock);
            bench.update(DELTA, (turn == 0).then_some(&mut player));
            match bench.platforms.take_draws() {
                36 => bursts.push(turn),
                6 => shakes.push(turn),
                0 => {}
                n => panic!("unexpected draw count {n} on turn {turn}"),
            }
        }
        assert_eq!(bursts, [0, 13]);
        assert_eq!(shakes, [2, 5, 8, 11, 14, 17, 20, 23, 26, 29, 32]);
    }

    #[test]
    fn zip_sparks_only_on_the_outward_leg_and_shakes_on_arrival() {
        let mut bench = zip_mover();
        let mut player = bench.rider();
        let mut draws = 0;
        let mut arrivals = Vec::new();
        let mut clock = 0.0;
        for turn in 0..210 {
            clock += DELTA;
            bench.platforms.begin_particles(clock);
            bench.update(DELTA, (turn == 0).then_some(&mut player));
            draws += bench.platforms.take_draws();
            if bench.platforms.take_zip_arrival() {
                arrivals.push(turn);
            }
        }
        assert_eq!(arrivals, [37]);
        // Five spark bursts. Count the 0.04 s boundaries in the three shakes.
        assert_eq!(draws, 5 * 24 + (2 + 5 + 5) * 2);
    }

    #[test]
    fn zip_scrapes_only_along_the_leading_edge_of_a_straight_move() {
        let mut world = World::default();
        world.add_solid(Rect::new(16, -8, 8, 8));
        let rect = Rect::new(0, 0, 24, 16);
        let scrape = |x, y| PlatformParticles::scrape_draws(&world, rect, Vec2::ZERO, vec2(x, y));
        assert_eq!(scrape(1.0, 0.0), 2 * 7);
        assert_eq!(scrape(-1.0, 0.0), 0);
        assert_eq!(scrape(1.0, 1.0), 0);
        assert_eq!(scrape(0.0, 0.0), 0);
    }

    #[test]
    fn a_switch_bursts_once_then_waits_for_the_icon_to_slow() {
        let mut platforms = Platforms::default();
        platforms.set_step(DELTA);
        platforms.objects.push(Object::TouchSwitch(TouchSwitch {
            position: Vec2::ZERO,
            activated: false,
            finished: false,
        }));
        platforms.activate_touch_switch(0);
        platforms.activate_touch_switch(0);
        assert_eq!(platforms.take_draws(), 32 * 6);
        let mut clock = 0.0;
        for _ in 0..117 {
            clock += DELTA;
            platforms.begin_particles(clock);
        }
        assert_eq!(platforms.take_draws(), 0);
        for _ in 0..2 {
            clock += DELTA;
            platforms.begin_particles(clock);
        }
        assert_eq!(platforms.take_draws(), 6);
    }

    #[test]
    fn gate_dust_checks_exposed_seams_only_in_the_travel_direction() {
        let mut world = World::default();
        let rect = Rect::new(0, 0, 16, 16);
        world.add_solid(Rect::new(-8, 0, 8, 16));
        world.add_solid(Rect::new(16, 0, 8, 8));
        world.add_solid(Rect::new(15, 8, 9, 8));
        assert_eq!(gate_dust(&world, rect, Vec2::ZERO, vec2(8.0, 0.0)), 14);
        assert_eq!(gate_dust(&world, rect, Vec2::ZERO, vec2(-8.0, 0.0)), 28);
        assert_eq!(gate_dust(&world, rect, Vec2::ZERO, vec2(0.0, 8.0)), 42);
    }

    #[test]
    fn gate_finish_overlaps_the_tween_and_checks_the_center_after_spin_down() {
        for blocked in [false, true] {
            let mut bench = Bench::new(|world| {
                vec![Object::SwitchGate(SwitchGate {
                    platform: world.add_solid(Rect::new(0, 0, 16, 16)),
                    start: Vec2::ZERO,
                    end: vec2(40.0, 0.0),
                    persistent: false,
                    sprite: "block".into(),
                    step: SwitchGateStep::Closed,
                })]
            });
            bench.platforms.switches_finished = true;
            let mut bursts = Vec::new();
            for age in 0..=180 {
                if age == 165 && blocked {
                    bench.world.add_solid(Rect::new(48, 8, 1, 1));
                }
                bench.update(DELTA, None);
                if age == 153 {
                    assert_eq!(bench.platforms.particles.timers.len(), 1);
                    assert!(bench.solid().collidable);
                }
                let draws = bench.platforms.take_draws();
                if draws > 0 {
                    bursts.push((age, draws));
                }
            }
            if blocked {
                assert!(bursts.is_empty());
            } else {
                assert_eq!(bursts, [(169, 32 * 6)]);
            }
            assert!(bench.solid().collidable);
            assert!(bench.platforms.particles.gate_finishes.is_empty());
        }
    }

    #[test]
    fn gate_trail_alternates_the_two_halves_of_an_odd_grid() {
        let mut bench = Bench::new(|world| {
            vec![Object::SwitchGate(SwitchGate {
                platform: world.add_solid(Rect::new(0, 0, 40, 24)),
                start: Vec2::ZERO,
                end: vec2(32.0, 0.0),
                persistent: false,
                sprite: "block".into(),
                step: SwitchGateStep::Opening { left: 2.0, odd: false },
            })]
        });
        let mut bursts = Vec::new();
        let mut clock = 0.0;
        for _ in 0..12 {
            clock += DELTA;
            bench.platforms.begin_particles(clock);
            bench.update(DELTA, None);
            let draws = bench.platforms.take_draws();
            if draws > 0 {
                bursts.push(draws);
            }
        }
        assert_eq!(bursts, [7 * 6, 8 * 6]);
    }

    #[test]
    fn only_feather_flight_reaches_the_outer_touch_switch_area() {
        let mut platforms = Platforms::default();
        platforms.objects.push(Object::TouchSwitch(TouchSwitch {
            position: Vec2::ZERO,
            activated: false,
            finished: false,
        }));

        // Both hurtboxes miss the right edge at x = 8 but cross x = 15.
        let mut player = Player::new((17, 6), Inventory::default());
        assert_eq!(player.state(), State::Normal);
        platforms.touch(&player);
        assert!(!platforms.switches_finished);

        player.start_flight(&mut Solids(&World::default()));
        assert_eq!(player.state(), State::Fly);
        platforms.touch(&player);
        assert!(platforms.switches_finished);
    }

    #[test]
    fn steering_contacts_sound_once_per_edge_and_last_switch_has_both_parts() {
        let rect = Rect::new(0, 0, 16, 16);
        let mut effects = vec![];
        let mut buttons = 0;
        for x in [-8, -8, 16] {
            button_sounds(
                &mut buttons,
                rect,
                false,
                Some(PlayerRect::new(x, 0, 8, 8)),
                &mut effects,
            );
        }
        button_sounds(&mut buttons, rect, false, None, &mut effects);
        let paths: Vec<_> = effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Sound { event, .. } => event.rsplit('_').next(),
                _ => None,
            })
            .collect();
        assert_eq!(paths, ["depress", "depress", "release", "release"]);
        let mut platforms = Platforms::default();
        platforms.objects.push(Object::TouchSwitch(TouchSwitch {
            position: Vec2::ZERO,
            activated: false,
            finished: false,
        }));
        platforms.activate_touch_switch(0);
        platforms.activate_touch_switch(0);
        assert!(matches!(
            platforms.take_effects().as_slice(),
            [
                Effect::SwitchBurst(_),
                Effect::Sound { .. },
                Effect::Sound {
                    event: "event:/game/general/touchswitch_last_oneshot",
                    ..
                },
                Effect::LoopStarted {
                    event: "event:/game/general/touchswitch_last_cutoff",
                    object: 0
                },
            ]
        ));
        assert_eq!(nonsolid_sound(rect, true).1, vec2(8.0, 8.0));
        assert!(nonsolid_sound(rect, false).0.ends_with("_out"));
    }

    /// How long update `n` is, the first being 0.
    type Rate = fn(usize) -> f32;
    const FULL: Rate = |_| DELTA;
    /// An even slow motion, at which no wait ends on the edge of a tick.
    const SLOW: Rate = |_| DELTA * 0.65;
    /// From half speed to full in a second, as after one of the Summit's gems.
    const GEM: Rate = |n| DELTA * (0.5 + (n + 1) as f32 * DELTA * 0.5).min(1.0);
    /// What a gem leaves behind.
    const FAST: Rate = |_| DELTA * 1.00833;

    struct Bench {
        world: World,
        platforms: Platforms,
    }

    impl Bench {
        fn new(make: impl FnOnce(&mut World) -> Vec<Object>) -> Bench {
            let mut world = World::default();
            let objects = make(&mut world);
            let platforms = Platforms {
                objects,
                room: Rect::new(-1000, -1000, 3000, 3000),
                tick: DELTA,
                ..Platforms::default()
            };
            Bench { world, platforms }
        }

        /// The first object's solid.
        fn solid(&self) -> &solids::Platform {
            let id = self.platforms.objects[0].platform().unwrap();
            self.world.platform(id).unwrap()
        }

        /// Where it is, with its part of a pixel.
        fn x(&self) -> f32 {
            self.solid().rect.x as f32 + self.solid().remainder[0]
        }

        fn update(&mut self, tick: f32, player: Option<&mut Player>) {
            let input = PlayerInput::default();
            self.platforms.set_step(tick);
            self.platforms.update(&mut self.world, player, &input, Input::default());
        }

        fn rider(&self) -> Player {
            let rect = self.solid().rect;
            Player::new((rect.x + rect.width / 2, rect.y), Inventory::default())
        }

        /// The updates in which what `look` sees changes, if someone always
        /// stands on the first object.
        fn changes<T: PartialEq>(&mut self, rate: Rate, look: impl Fn(&Bench) -> T) -> Vec<usize> {
            let mut found = Vec::new();
            for n in 0..700 {
                let before = look(self);
                let mut rider = self.rider();
                self.update(rate(n), Some(&mut rider));
                if look(self) != before {
                    found.push(n);
                }
            }
            found
        }
    }

    /// The first and last of each unbroken row of updates.
    fn rows(updates: &[usize]) -> Vec<usize> {
        let mut found: Vec<usize> = Vec::new();
        for (index, n) in updates.iter().enumerate() {
            if index == 0 || updates[index - 1] + 1 != *n {
                found.push(*n);
            }
            if updates.get(index + 1) != Some(&(n + 1)) {
                found.push(*n);
            }
        }
        found
    }

    fn zip_mover() -> Bench {
        Bench::new(|world| {
            vec![Object::ZipMover(ZipMover {
                platform: world.add_solid(Rect::new(0, 0, 24, 16)),
                start: vec2(0.0, 0.0),
                target: vec2(100.0, 0.0),
                theme: Theme::Normal,
                percent: 0.0,
                step: ZipStep::Waiting,
            })]
        })
    }

    /// Leaves the room when it has gone 61 pixels to the right.
    fn move_block() -> Bench {
        let mut bench = Bench::new(|world| {
            vec![Object::MoveBlock(MoveBlock {
                platform: world.add_solid(Rect::new(0, 0, 16, 16)),
                home: Rect::new(0, 0, 16, 16),
                direction: Direction::Right,
                can_steer: false,
                fast: true,
                angle: 0.0,
                speed: 0.0,
                step: MoveStep::Idling,
                target_angle: 0.0,
                target_speed: 0.0,
                no_steer_timer: MOVE_NO_STEER_TIME,
                crash_timer: MOVE_CRASH_TIME,
                crash_reset_timer: MOVE_CRASH_RESET_TIME,
                triggered: false,
                trail: 0.0,
            })]
        });
        bench.platforms.room = Rect::new(-1000, -1000, 1076, 3000);
        bench
    }

    fn temple_gate(world: &mut World, gate_type: TempleGateType) -> Object {
        let home = Rect::new(40, 0, 8, 48);
        Object::TempleGate(TempleGate {
            platform: world.add_solid(home),
            home,
            gate_type,
            sprite: "default".into(),
            claimed_by_switch: false,
            open: false,
            step: TempleGateStep::Closed,
            draw_height: 48.0,
            draw_speed: 200.0,
            holding_wait: 0.2,
            shake: 0.0,
            lock_state: false,
        })
    }

    fn is_open(bench: &Bench) -> bool {
        bench.platforms.objects.iter().any(|object| matches!(object, Object::TempleGate(gate) if gate.open))
    }

    /// Checks one kind of platform at each speed. The numbers come from the
    /// original's own routines, worked out apart from this module.
    fn check(name: &str, wanted: [&[usize]; 4], seen: impl Fn(Rate) -> Vec<usize>) {
        let rates = [("full", FULL), ("slow", SLOW), ("gem", GEM), ("fast", FAST)];
        for ((speed, rate), wanted) in rates.into_iter().zip(wanted) {
            let seen = seen(rate);
            assert_eq!(&seen[..wanted.len().min(seen.len())], wanted, "{name}, {speed} speed");
        }
    }

    /// Off, there, off again, home, and off once more with the same rider.
    #[test]
    fn a_zip_mover_keeps_the_time_of_each_tick() {
        let wanted: [&[usize]; 4] = [&[8, 37, 69, 188, 227], &[12, 58, 107, 291, 351], &[13, 51, 84, 203, 242], &[8, 37, 69, 188, 227]];
        check("zip mover", wanted, |rate| {
            let percent = |bench: &Bench| match &bench.platforms.objects[0] {
                Object::ZipMover(zip) => zip.percent,
                _ => unreachable!(),
            };
            rows(&zip_mover().changes(rate, percent))
        });
    }

    /// Gone from under a rider, and back.
    #[test]
    fn a_crumble_platform_keeps_the_time_of_each_tick() {
        let wanted: [&[usize]; 4] = [&[37, 158], &[57, 243], &[52, 174], &[37, 158]];
        check("crumble platform", wanted, |rate| {
            let mut bench = Bench::new(|world| {
                let home = Rect::new(0, 0, 32, 8);
                vec![Object::CrumblePlatform(CrumblePlatform {
                    platform: world.add_solid(home),
                    home,
                    step: CrumbleStep::Waiting,
                })]
            });
            bench.changes(rate, |bench| bench.solid().collidable)
        });
    }

    #[test]
    fn a_crumble_platform_rechecks_its_rider_on_the_return_tick() {
        let mut bench = Bench::new(|world| {
            let home = Rect::new(0, 0, 16, 8);
            vec![Object::CrumblePlatform(CrumblePlatform {
                platform: world.add_solid(home),
                home,
                step: CrumbleStep::Waiting,
            })]
        });
        let mut rider = bench.rider();
        for _ in 0..=37 {
            bench.update(DELTA, Some(&mut rider));
        }
        assert!(!bench.solid().collidable);

        // A rider who leaves immediately still starts the next crumble.
        for _ in 0..121 {
            bench.update(DELTA, Some(&mut rider));
        }
        assert!(bench.solid().collidable);
        for _ in 0..12 {
            bench.update(DELTA, None);
        }
        assert!(bench.solid().collidable);
        bench.update(DELTA, None);
        assert!(!bench.solid().collidable);

        // With continuous contact the hold runs for another 24 updates.
        for _ in 0..121 + 36 {
            bench.update(DELTA, Some(&mut rider));
        }
        assert!(bench.solid().collidable);
        bench.update(DELTA, Some(&mut rider));
        assert!(!bench.solid().collidable);
    }

    /// Moves, breaks, is gone, is solid again, waits for a rider, and moves.
    #[test]
    fn a_move_block_keeps_the_time_of_each_tick() {
        let wanted: [&[usize]; 4] = [&[13, 68, 81, 214, 264, 277], &[20, 105, 125, 330, 407, 427], &[22, 83, 96, 229, 279, 292], &[13, 67, 80, 212, 262, 275]];
        check("move block", wanted, |rate| {
            move_block().changes(rate, |bench| match &bench.platforms.objects[0] {
                Object::MoveBlock(block) => match block.step {
                    MoveStep::Idling | MoveStep::Starting(_) => 0,
                    MoveStep::Moving => 1,
                    MoveStep::Breaking(_) => 2,
                    MoveStep::Gone(_) => 3,
                    MoveStep::Reforming(_) | MoveStep::Returning(_) => 4,
                },
                _ => unreachable!(),
            })
        });
    }

    /// Off after the last touch switch, and there.
    #[test]
    fn a_switch_gate_keeps_the_time_of_each_tick() {
        let wanted: [&[usize]; 4] = [&[45, 164], &[70, 254], &[61, 180], &[45, 164]];
        check("switch gate", wanted, |rate| {
            let gate = || {
                let mut bench = Bench::new(|world| {
                    vec![Object::SwitchGate(SwitchGate {
                        platform: world.add_solid(Rect::new(0, 0, 32, 32)),
                        start: vec2(0.0, 0.0),
                        end: vec2(40.0, 0.0),
                        persistent: false,
                        sprite: "block".into(),
                        step: SwitchGateStep::Closed,
                    })]
                });
                bench.platforms.switches_finished = true;
                bench
            };
            let is_there = |bench: &Bench| {
                matches!(&bench.platforms.objects[0], Object::SwitchGate(gate) if gate.step == SwitchGateStep::Open)
            };
            vec![gate().changes(rate, Bench::x)[0], gate().changes(rate, is_there)[0]]
        });
    }

    #[test]
    fn temple_gates_keep_the_time_of_each_tick() {
        let by_dash: [&[usize]; 4] = [&[23], &[37], &[37], &[23]];
        check("gate of a dash switch", by_dash, |rate| {
            let mut bench = Bench::new(|world| {
                let platform = world.add_solid(Rect::new(0, 0, 8, 16));
                let switch = Object::DashSwitch(DashSwitch {
                    platform,
                    side: Direction::Right,
                    persistent: false,
                    all_gates: false,
                    sprite: "default".into(),
                    pressed: false,
                    flag: String::new(),
                    start: vec2(0.0, 0.0),
                    pressed_target: vec2(8.0, 0.0),
                    press_direction: vec2(1.0, 0.0),
                    speed_y: 0.0,
                    player_was_on: false,
                    claimed_gate: None,
                });
                vec![switch, temple_gate(world, TempleGateType::NearestSwitch)]
            });
            let id = bench.platforms.objects[0].platform().unwrap();
            bench.platforms.dashed_into(&mut bench.world, id, (1, 0));
            bench.changes(rate, is_open)
        });
        let by_touch: [&[usize]; 4] = [&[44], &[68], &[59], &[44]];
        check("gate of touch switches", by_touch, |rate| {
            let mut bench = Bench::new(|world| vec![temple_gate(world, TempleGateType::TouchSwitches)]);
            bench.platforms.switches_finished = true;
            bench.changes(rate, is_open)
        });
    }

    /// There, off home, and home, for a dash just before the first update.
    #[test]
    fn a_swap_block_keeps_the_time_of_each_tick() {
        let wanted: [&[usize]; 4] = [&[19, 47, 133], &[29, 73, 205], &[30, 62, 148], &[18, 47, 132]];
        check("swap block", wanted, |rate| {
            let mut bench = Bench::new(|world| {
                vec![Object::SwapBlock(SwapBlock {
                    platform: world.add_solid(Rect::new(0, 0, 16, 16)),
                    start: vec2(0.0, 0.0),
                    end: vec2(100.0, 0.0),
                    direction: (1, 0),
                    theme: Theme::Normal,
                    lerp: 0.0,
                    swapping: false,
                    target: 0.0,
                    speed: 0.0,
                    max_forward_speed: 3.6,
                    max_backward_speed: 3.6 * 0.4,
                    return_timer: 0.0,
                    trail: 0.0,
                })]
            });
            bench.platforms.dash_started(vec2(1.0, 0.0));
            let seen = rows(&bench.changes(rate, |bench| match &bench.platforms.objects[0] {
                Object::SwapBlock(block) => block.lerp,
                _ => unreachable!(),
            }));
            assert_eq!(seen[0], 0, "off at once");
            seen[1..].to_vec()
        });
    }

    /// Lift is the way gone over the time that the tick lasts, so a rider gets
    /// the same push in slow motion while they go less far.
    #[test]
    fn riders_go_by_the_length_of_the_tick_and_keep_their_lift() {
        for (speed, rate) in [("full", FULL), ("slow", SLOW), ("gem", GEM), ("fast", FAST)] {
            for (name, mut bench) in [("zip mover", zip_mover()), ("move block", move_block())] {
                let mut rider = bench.rider();
                let start = rider.position().0;
                let mut checked = 0;
                for n in 0..60 {
                    let before = bench.x();
                    bench.update(rate(n), Some(&mut rider));
                    let gone = bench.x() - before;
                    if gone == 0.0 || !bench.solid().collidable {
                        continue;
                    }
                    let lift = bench.solid().lift_speed[0];
                    let wanted = gone / rate(n);
                    assert!((lift - wanted).abs() < 0.05, "{name}, {speed}, update {n}: {lift}, not {wanted}");
                    assert_eq!(rider.position().0 - start, bench.solid().rect.x, "{name}, {speed}, update {n}");
                    checked += 1;
                }
                assert!(checked > 20, "{name}, {speed}: {checked} moves");
            }
        }
    }

    #[test]
    fn component_motion_lifts_a_rider_without_leaving_lift_on_the_wall() {
        for mut bench in [move_block(), zip_mover()] {
            let mut rider = bench.rider();
            let start = rider.position();
            for _ in 0..30 {
                bench.update(DELTA, Some(&mut rider));
                let lift = bench.solid().lift_speed;
                bench.platforms.finish_moves(&mut bench.world);
                assert_eq!(bench.solid().lift_speed, [0.0; 2]);
                if rider.position() != start {
                    assert!(lift[0] > 0.0);
                    break;
                }
            }
            assert_ne!(rider.position(), start);
        }
    }

    /// The move block of `7-Summit e-11`: up, and at the common speed.
    fn move_block_up() -> Bench {
        let mut bench = move_block();
        let Object::MoveBlock(block) = &mut bench.platforms.objects[0] else { unreachable!() };
        (block.direction, block.fast) = (Direction::Up, false);
        (block.angle, block.target_angle) = (Direction::Up.angle(), Direction::Up.angle());
        bench
    }

    fn is_at_rest(bench: &Bench) -> bool {
        match &bench.platforms.objects[0] {
            Object::ZipMover(zip) => zip.step == ZipStep::Waiting,
            Object::MoveBlock(block) => block.step == MoveStep::Idling,
            Object::CrumblePlatform(platform) => platform.step == CrumbleStep::Waiting,
            _ => unreachable!(),
        }
    }

    /// Someone who has just died with their feet at `by` from the middle of the
    /// first object's top.
    fn dead_at(bench: &Bench, by: (i32, i32)) -> Player {
        let mut player = bench.rider();
        let (x, y) = player.position();
        player.set_position((x + by.0, y + by.1));
        assert!(player.kill(Vec2::ZERO));
        player
    }

    /// The original, recorded: a move block in `7-Summit e-11` goes from `Idling` to
    /// `Moving` on the tick in which its spikes kill, first moves 13 updates later,
    /// and is 73.5 px up 91 updates later, when the room reloads. A zip mover in
    /// `1-ForsakenCity 11` shakes the view 37 updates after such a death, as after a
    /// living player's touch. It was not seen itself.
    #[test]
    fn a_death_on_a_block_still_starts_it() {
        for (name, mut bench, first, last) in [("move block", move_block_up(), 13, 91), ("zip mover", zip_mover(), 8, 37)] {
            let home = (bench.solid().rect, bench.solid().remainder);
            let mut dead = dead_at(&bench, (0, 0));
            let died_at = dead.position();
            bench.update(DELTA, Some(&mut dead));
            assert!(!is_at_rest(&bench), "{name}");
            for n in 1..=last {
                bench.update(DELTA, None);
                let has_moved = (bench.solid().rect, bench.solid().remainder) != home;
                assert_eq!(has_moved, n >= first, "{name}, update {n}");
                if let Object::ZipMover(zip) = &bench.platforms.objects[0] {
                    assert_eq!(matches!(zip.step, ZipStep::ForwardWait(_)), n == last, "arrives, update {n}");
                }
            }
            assert_eq!(dead.position(), died_at, "{name}: nothing carries the dead");
            if name == "move block" {
                let y = bench.solid().rect.y as f32 + bench.solid().remainder[1];
                assert!((y + 73.50015).abs() < 0.001, "{y}, not as recorded");
            }
        }
    }

    /// Only a touch counts, and `None`, as on later ticks and after Retry, is nobody.
    /// No spawn point stands on such a block, so those who come back stay left out.
    #[test]
    fn a_death_beside_a_block_or_before_the_tick_leaves_it_at_rest() {
        for make in [zip_mover, move_block_up] {
            // Just above it, and right beside it with the feet lower than its top.
            let beside = -4 - make().rider().position().0;
            for by in [(0, -1), (0, -3), (beside, 8)] {
                let mut bench = make();
                let mut dead = dead_at(&bench, by);
                bench.update(DELTA, Some(&mut dead));
                assert!(is_at_rest(&bench), "{by:?}");
            }
            let mut bench = make();
            bench.update(DELTA, None);
            assert!(is_at_rest(&bench));
            let mut back = Player::respawning(bench.rider().position(), Inventory::default());
            bench.update(DELTA, Some(&mut back));
            assert!(is_at_rest(&bench));
        }
    }

    /// `HasPlayerOnTop` and `HasPlayerClimbing` do not find the dead: they steer no
    /// block, and no crumbling platform breaks under them.
    #[test]
    fn the_dead_ride_but_are_not_on_top() {
        let mut bench = move_block();
        let mut rider = bench.rider();
        for _ in 0..20 {
            bench.update(DELTA, Some(&mut rider));
        }
        let Object::MoveBlock(block) = &mut bench.platforms.objects[0] else { unreachable!() };
        assert_eq!(block.step, MoveStep::Moving);
        (block.can_steer, block.no_steer_timer) = (true, 0.0);
        let mut dead = dead_at(&bench, (0, 0));
        let died_at = dead.position();
        let down = Input { move_y: 1, ..Input::default() };
        bench.platforms.update(&mut bench.world, Some(&mut dead), &PlayerInput::default(), down);
        let Object::MoveBlock(block) = &bench.platforms.objects[0] else { unreachable!() };
        assert_eq!((block.target_angle, block.no_steer_timer), (0.0, MOVE_NO_STEER_TIME));
        assert_eq!(dead.position(), died_at);

        let mut bench = Bench::new(|world| {
            let home = Rect::new(0, 0, 32, 8);
            vec![Object::CrumblePlatform(CrumblePlatform {
                platform: world.add_solid(home),
                home,
                step: CrumbleStep::Waiting,
            })]
        });
        let mut dead = dead_at(&bench, (0, 0));
        bench.update(DELTA, Some(&mut dead));
        assert!(is_at_rest(&bench));
    }

    /// A block that a wall has broken goes home with the part of a pixel that it
    /// had there, as one did in the original. The next ride is that much off the
    /// first all the way, and so on another whole pixel for part of it.
    #[test]
    fn a_broken_move_block_takes_its_part_of_a_pixel_home() {
        let mut bench = move_block();
        bench.platforms.room = Rect::new(-1000, -1000, 3000, 3000);
        bench.world.add_solid(Rect::new(328, -24, 8, 64));
        let mut seen = Vec::new();
        for _ in 0..700 {
            let mut rider = bench.rider();
            bench.update(DELTA, Some(&mut rider));
            let block = bench.solid();
            seen.push((block.rect.x, block.remainder[0], block.collidable));
        }
        let gone = seen.iter().position(|(_, _, solid)| !solid).unwrap();
        let (x, part, _) = seen[gone];
        assert_eq!((gone, x), (291, 0), "home after it has broken");
        assert!((part + 0.24936).abs() < 0.0001, "{part} px, not the recorded -0.24936");
        // The updates in which each ride makes its first move.
        let (first, second) = (13, 487);
        let mut other_pixels = 0;
        for n in 0..200 {
            let (one, two) = (seen[first + n], seen[second + n]);
            let apart = (two.0 as f32 + two.1) - (one.0 as f32 + one.1);
            assert!((apart + 0.24936).abs() < 0.001, "update {n} of the second ride: {apart} px apart");
            other_pixels += usize::from(one.0 != two.0);
        }
        assert_eq!(other_pixels, 51);
    }

    #[test]
    fn a_move_block_takes_the_levels_numbers_for_its_particles() {
        let mut bench = move_block();
        let mut rider = bench.rider();
        bench.update(DELTA, Some(&mut rider));
        // A particle for every other pixel of each side but the top, where the
        // rider is in the way.
        assert_eq!(bench.platforms.take_draws(), (8 + 8 + 8) * 6);

        bench.platforms.particles.trail_interval = true;
        let mut trail = Vec::new();
        for _ in 0..60 {
            bench.update(DELTA, None);
            trail.push(bench.platforms.take_draws());
        }
        // Half a particle each time for a block 16 pixels high.
        let moving: Vec<_> = trail.into_iter().skip_while(|draws| *draws == 0).collect();
        assert_eq!(moving[..4], [6, 0, 6, 0]);
    }

    #[test]
    fn a_temple_gate_shakes_as_it_opens_and_starts_over_as_it_shuts() {
        let mut bench = Bench::new(|world| vec![temple_gate(world, TempleGateType::NearestSwitch)]);
        bench.platforms.particles.crumble_interval = true;
        let Bench { world, platforms } = &mut bench;
        let Object::TempleGate(gate) = &mut platforms.objects[0] else {
            unreachable!()
        };
        gate.open(world);
        let count = |bench: &mut Bench, ticks: usize| -> u32 {
            (0..ticks)
                .map(|_| {
                    bench.update(DELTA, None);
                    bench.platforms.take_draws()
                })
                .sum()
        };
        assert_eq!(count(&mut bench, 5), 5 * 2);
        let Bench { world, platforms } = &mut bench;
        let Object::TempleGate(gate) = &mut platforms.objects[0] else {
            unreachable!()
        };
        gate.set_closed(world);
        // 0.2 seconds take 12 ticks, and the last ends the shaking.
        assert_eq!(count(&mut bench, 30), 11 * 2);
    }

    #[test]
    fn a_bounce_off_its_spring_sinks_a_moving_platform() {
        let mut bench = Bench::new(|world| {
            vec![Object::MovingPlatform(MovingPlatform {
                platform: world.add_one_way(0, 0, 32),
                start: vec2(0.0, 0.0),
                end: vec2(0.0, 0.0),
                sink: 0.0,
                time_left: 1.0,
                reverse: false,
                sink_timer: 0.0,
                last_sound_left: false,
            })]
        });
        bench.update(DELTA, None);
        assert_eq!(bench.solid().rect.y, 0);
        let id = bench.platforms.objects[0].platform().unwrap();
        assert!(bench.platforms.spring_bounced(id));
        (0..10).for_each(|_| bench.update(DELTA, None));
        assert!(bench.solid().rect.y > 0);
        (0..120).for_each(|_| bench.update(DELTA, None));
        assert_eq!(bench.solid().rect.y, 0);
    }
}
