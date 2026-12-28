//! Celeste 1.4 hazards, ported from the supplied game's recovered source.
//!
//! Load after the room's other platforms. Each unfrozen tick, call [`touch`]
//! after moving the player, then [`update`]. Effects tell the integrator what
//! to apply to the real `Player`, audio and renderer. In particular, apply
//! [`Effect::BlockMoved`] with that platform temporarily non-collidable and
//! call `Player::solid_moved`; apply [`Effect::Kill`] with `Player::die`.
//!
//! Ordinary `spikesUp`, `spikesDown`, `spikesLeft` and `spikesRight` remain in
//! `entities`. This module owns spinners (crystal and dust variants), rotating
//! and track spinners, crush blocks, rising/sandwich lava, ice/fire barriers,
//! and trigger spikes. Positions are world pixels, with y pointing down.
//!
//! Rendering, dust-edge shaders, holdables and audio-loop ownership are not
//! implemented. Sandwich lava persistence between rooms belongs to the caller.

use crate::geometry::Hitbox;
use crate::maps::{Point, Room};
use crate::player::{Facing, Player, State, Vec2, vec2};
use crate::runtime::{Random, calc};
use crate::save::CoreMode;
use crate::solids::{Axis, PlatformId, PlatformKind, Rect, World};

pub const DELTA: f32 = 0.016_666_7;

const SPINNER_RADIUS: f32 = 6.0;
const ROTATION_TIME: f32 = 1.8;
const TRACK_PAUSES: [f32; 3] = [0.3, 0.2, 0.6];
const TRACK_MOVES: [f32; 3] = [0.9, 0.4, 0.3];
const CRUSH_SPEED: f32 = 240.0;
const CRUSH_ACCEL: f32 = 500.0;
const RETURN_SPEED: f32 = 60.0;
const RETURN_ACCEL: f32 = 160.0;
const TRIGGER_DELAY: f32 = 0.4;
const TRIGGER_RECHECK_DELAY: f32 = 0.05;

pub const HANDLED: [&str; 12] = [
    "spinner",
    "rotateSpinner",
    "trackSpinner",
    "crushBlock",
    "risingLava",
    "sandwichLava",
    "iceBlock",
    "fireBarrier",
    "triggerSpikesUp",
    "triggerSpikesDown",
    "triggerSpikesLeft",
    "triggerSpikesRight",
];

/// A snapshot of the real player. `just_respawned` and `invincible` come from
/// the session because they are not stored in `player::Player`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayerView {
    pub position: Point,
    pub center: Point,
    pub hitbox: Rect,
    pub hurtbox: Rect,
    pub speed: Vec2,
    pub facing: Facing,
    pub state: State,
    pub just_respawned: bool,
    /// The original's cutscene dummy state (11).
    pub dummy: bool,
    pub invincible: bool,
}

impl PlayerView {
    pub fn new(player: &Player, just_respawned: bool, invincible: bool) -> Self {
        let mut view = Self {
            position: vec_point(player.exact_position()),
            center: vec_point(player.center()),
            hitbox: player_rect(player.hitbox()),
            hurtbox: player_rect(player.hurtbox()),
            speed: player.speed,
            facing: player.facing,
            state: player.state(),
            just_respawned,
            dummy: player.state() == State::Dummy,
            invincible,
        };
        // The original temporarily installs the hurtbox before hazard
        // callbacks. `Player::touch` is the current public equivalent and also
        // changes `center()`, which decides barrier knockback direction.
        let mut player = player.clone();
        player.touch(|player| {
            view.center = vec_point(player.center());
            view.hurtbox = player_rect(player.hurtbox());
        });
        view
    }

    fn living(&self) -> bool {
        !matches!(self.state, State::Dead | State::Respawn)
    }
}

impl From<&Player> for PlayerView {
    fn from(player: &Player) -> Self {
        Self::new(player, false, false)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Kill {
        hazard: HazardKind,
        entity_id: i32,
        direction: Vec2,
        /// Whether `Player.Die` accepts this hit. False during invincibility
        /// for ordinary hazards; lava handles its assist branch separately.
        lethal: bool,
    },
    /// The world already moved this platform. Carry or push the player with
    /// the platform excluded from their collision world.
    BlockMoved {
        id: PlatformId,
        from: Rect,
        to: Rect,
        lift_speed: (f32, f32),
    },
    DashRebound {
        entity_id: i32,
        direction: (i32, i32),
    },
    LavaBoost {
        entity_id: i32,
        vertical_speed: f32,
        refill_dash: bool,
    },
    Sound {
        event: &'static str,
        position: Point,
        parameters: Vec<(&'static str, f32)>,
    },
    SoundLoop {
        entity_id: i32,
        event: Option<&'static str>,
        position: Point,
        parameters: Vec<(&'static str, f32)>,
    },
    Shake {
        direction: (f32, f32),
        seconds: f32,
    },
    Rumble {
        strong: bool,
    },
    Particles {
        kind: ParticleKind,
        position: Point,
        direction: (f32, f32),
        count: u32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParticleKind {
    DustMove,
    BladeTrail,
    StarTrail,
    CrushActivate,
    CrushImpact,
    CrushCrushing,
    LavaDeactivate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HazardKind {
    Spinner,
    RotateSpinner,
    TrackSpinner,
    CrushBlock,
    RisingLava,
    SandwichLava,
    IceBlock,
    FireBarrier,
    TriggerSpikes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpinnerStyle {
    Crystal,
    Dust,
    Blade,
    Star,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrystalColor {
    Blue,
    Red,
    Purple,
    Rainbow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackSpeed {
    Slow = 0,
    Normal = 1,
    Fast = 2,
}

impl TrackSpeed {
    fn parse(text: Option<std::borrow::Cow<'_, str>>) -> Self {
        match text.as_deref().map(str::to_ascii_lowercase).as_deref() {
            Some("slow") => Self::Slow,
            Some("fast") => Self::Fast,
            _ => Self::Normal,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrushAxes {
    Both,
    Horizontal,
    Vertical,
}

impl CrushAxes {
    fn parse(text: Option<std::borrow::Cow<'_, str>>) -> Self {
        match text.as_deref().map(str::to_ascii_lowercase).as_deref() {
            Some("horizontal") => Self::Horizontal,
            Some("vertical") => Self::Vertical,
            _ => Self::Both,
        }
    }

    fn allows(self, direction: Vec2) -> bool {
        match self {
            Self::Both => true,
            Self::Horizontal => direction.x != 0.0 && direction.y == 0.0,
            Self::Vertical => direction.y != 0.0 && direction.x == 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    fn vector(self) -> Vec2 {
        match self {
            Self::Up => vec2(0.0, -1.0),
            Self::Down => vec2(0.0, 1.0),
            Self::Left => vec2(-1.0, 0.0),
            Self::Right => vec2(1.0, 0.0),
        }
    }

    fn perpendicular(self) -> Vec2 {
        match self {
            Self::Up | Self::Down => vec2(1.0, 0.0),
            Self::Left | Self::Right => vec2(0.0, 1.0),
        }
    }

    fn attachment_probe(self, position: Point) -> Point {
        let vector = self.vector();
        pt(position.x - vector.x, position.y - vector.y)
    }
}

#[derive(Clone, Copy, Debug)]
struct Attachment {
    platform: PlatformId,
    offset: Point,
}

impl Attachment {
    /// Finds a real platform, never terrain (`SolidTiles.AllowStaticMovers` is
    /// false). `offset` is the entity position relative to that platform.
    /// `outside` is for `CollideCheckOutside`: the fixture must not already
    /// overlap the platform, and `probe` is where its entity position moves.
    fn find(
        world: &World,
        position: Point,
        collider_at: impl Fn(Point, Rect) -> bool,
        probe: Point,
        one_way_outside: bool,
        outside: bool,
    ) -> Option<Self> {
        world.platforms().iter().find_map(|platform| {
            let collides = |at| collider_at(at, platform.rect);
            let riding = match platform.kind {
                PlatformKind::Solid => collides(probe) && (!outside || !collides(position)),
                // Trigger spikes use ordinary overlap for their sole jump-thru
                // attachment (up); rotate spinners use a center-point probe.
                PlatformKind::OneWay if one_way_outside => {
                    collides(probe) && (!outside || !collides(position))
                }
                PlatformKind::OneWay => collides(probe),
            };
            riding.then(|| Self {
                platform: platform.id,
                offset: pt(position.x - platform.rect.x as f32, position.y - platform.rect.y as f32),
            })
        })
    }

    fn position(&self, world: &World) -> Option<Point> {
        let platform = world.platform(self.platform)?;
        Some(pt(
            platform.rect.x as f32 + self.offset.x,
            platform.rect.y as f32 + self.offset.y,
        ))
    }
}

#[derive(Clone, Debug)]
struct StaticSpinner {
    id: i32,
    position: Point,
    style: SpinnerStyle,
    color: CrystalColor,
    attachment: Option<Attachment>,
    mover_enabled: bool,
    visible: bool,
    established: bool,
    collidable: bool,
    interval_offset: f32,
    random_seed: i32,
    removed: bool,
}

#[derive(Clone, Debug)]
struct RotateSpinner {
    id: i32,
    style: SpinnerStyle,
    center: Point,
    position: Point,
    length: f32,
    rotation: f32,
    clockwise: bool,
    moving: bool,
    falling: bool,
    attachment: Option<Attachment>,
    mover_enabled: bool,
    removed: bool,
}

#[derive(Clone, Debug)]
struct TrackSpinner {
    id: i32,
    style: SpinnerStyle,
    start: Point,
    end: Point,
    position: Point,
    speed: TrackSpeed,
    percent: f32,
    up: bool,
    pause: f32,
    moving: bool,
    has_started: bool,
    trail: bool,
    color: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ReturnState {
    from: Point,
    direction: Vec2,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum CrushPhase {
    Idle,
    StartAttack,
    Wait(f32),
    Attacking,
    ImpactWait(f32),
    Returning,
    ReturnYield,
    WaypointWait(f32),
    Finished,
}

#[derive(Clone, Debug)]
struct CrushBlock {
    id: i32,
    platform: PlatformId,
    axes: CrushAxes,
    chill_out: bool,
    giant: bool,
    can_activate: bool,
    direction: Vec2,
    phase: CrushPhase,
    speed: f32,
    slowing: bool,
    return_stack: Vec<ReturnState>,
    waypoint_sound_delay: f32,
    removed: bool,
}

#[derive(Clone, Debug)]
struct RisingLava {
    id: i32,
    x: f32,
    y: f32,
    intro: bool,
    waiting: bool,
    delay: f32,
    assist_from_y: Option<(f32, f32, f32)>,
    cold: bool,
    color_lerp: f32,
}

#[derive(Clone, Debug)]
struct SandwichLava {
    id: i32,
    x: f32,
    start_x: f32,
    room_bottom: f32,
    y: f32,
    waiting: bool,
    leaving: bool,
    leave_timer: f32,
    delay: f32,
    assist: Option<(f32, f32, f32, f32)>,
    cold: bool,
    color_lerp: f32,
    top_offset: f32,
    bottom_offset: f32,
    removed: bool,
}

#[derive(Clone, Debug)]
struct Barrier {
    id: i32,
    kind: HazardKind,
    area: Rect,
    platform: PlatformId,
    active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TriggerSpike {
    pub triggered: bool,
    pub delay: f32,
    pub extension: f32,
    pub rotation: f32,
    pub tentacle_frame: f32,
    pub out_distance: i32,
}

#[derive(Clone, Debug)]
struct TriggerSpikes {
    id: i32,
    position: Point,
    direction: Direction,
    size: i32,
    spikes: Vec<TriggerSpike>,
    attachment: Option<Attachment>,
    mover_enabled: bool,
    removed: bool,
}

#[derive(Clone, Debug)]
enum Hazard {
    Static(StaticSpinner),
    Rotate(RotateSpinner),
    Track(TrackSpinner),
    Crush(CrushBlock),
    Rising(RisingLava),
    Sandwich(SandwichLava),
    Barrier(Barrier),
    Trigger(TriggerSpikes),
}

impl Hazard {
    fn id(&self) -> i32 {
        match self {
            Self::Static(h) => h.id,
            Self::Rotate(h) => h.id,
            Self::Track(h) => h.id,
            Self::Crush(h) => h.id,
            Self::Rising(h) => h.id,
            Self::Sandwich(h) => h.id,
            Self::Barrier(h) => h.id,
            Self::Trigger(h) => h.id,
        }
    }

    fn kind(&self) -> HazardKind {
        match self {
            Self::Static(_) => HazardKind::Spinner,
            Self::Rotate(_) => HazardKind::RotateSpinner,
            Self::Track(_) => HazardKind::TrackSpinner,
            Self::Crush(_) => HazardKind::CrushBlock,
            Self::Rising(_) => HazardKind::RisingLava,
            Self::Sandwich(_) => HazardKind::SandwichLava,
            Self::Barrier(h) => h.kind,
            Self::Trigger(_) => HazardKind::TriggerSpikes,
        }
    }

    fn removed(&self) -> bool {
        match self {
            Self::Static(h) => h.removed,
            Self::Rotate(h) => h.removed,
            Self::Crush(h) => h.removed,
            Self::Sandwich(h) => h.removed,
            Self::Trigger(h) => h.removed,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub position: Point,
    pub size: (f32, f32),
}

impl View {
    fn right(self) -> f32 {
        self.position.x + self.size.0
    }

    fn bottom(self) -> f32 {
        self.position.y + self.size.1
    }

    fn contains_spinner(self, at: Point) -> bool {
        at.x > self.position.x - 16.0
            && at.y > self.position.y - 16.0
            && at.x < self.right() + 16.0
            && at.y < self.bottom() + 16.0
    }

    fn contains_dust(self, at: Point) -> bool {
        at.x + 16.0 >= self.position.x
            && at.y + 16.0 >= self.position.y
            && at.x - 16.0 <= self.right()
            && at.y - 16.0 <= self.bottom()
    }
}

#[derive(Clone, Debug)]
pub struct Hazards {
    room: Rect,
    area_id: usize,
    room_name: String,
    core_mode: CoreMode,
    time: f32,
    hazards: Vec<Hazard>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadError {
    pub entity_id: i32,
    pub entity: String,
    pub problem: &'static str,
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}: {}", self.entity, self.entity_id, self.problem)
    }
}

impl std::error::Error for LoadError {}

impl Hazards {
    pub fn load(
        room: &Room,
        area_id: usize,
        core_mode: CoreMode,
        world: &mut World,
        player: Option<&PlayerView>,
        non_respawn_intro: bool,
        random_seed: i32,
    ) -> Result<Self, LoadError> {
        let bounds = room.bounds;
        let room_rect = rect(bounds.x, bounds.y, bounds.width, bounds.height);
        let place = |at: Point| pt(bounds.x as f32 + at.x, bounds.y as f32 + at.y);
        let mut random = Random::new(random_seed);
        let mut result = Self {
            room: room_rect,
            area_id,
            room_name: room.name.clone(),
            core_mode,
            time: 0.0,
            hazards: Vec::new(),
        };
        for entity in &room.entities {
            let id = entity.id;
            let position = place(entity.position);
            let flag = |key| entity.attributes.bool(key).unwrap_or(false);
            let error = |problem| LoadError {
                entity_id: id,
                entity: entity.name.clone(),
                problem,
            };
            let hazard = match entity.name.as_str() {
                "spinner" => {
                    let style = if result.dust_style() { SpinnerStyle::Dust } else { SpinnerStyle::Crystal };
                    let (interval_offset, random_seed) = match style {
                        SpinnerStyle::Dust => {
                            let offset = random.unit();
                            let (_, seed) = dust_graphic_draws(&mut random, true);
                            (offset, seed)
                        }
                        _ => (random.unit(), random.next()),
                    };
                    let mut color = match area_id {
                        5 => CrystalColor::Red,
                        6 => CrystalColor::Purple,
                        10 => CrystalColor::Rainbow,
                        _ => CrystalColor::Blue,
                    };
                    if area_id == 9 {
                        color = if core_mode == CoreMode::Cold { CrystalColor::Blue } else { CrystalColor::Red };
                    }
                    let attachment = if flag("attachToSolid") {
                        Attachment::find(world, position, |at, platform| spinner_collider(at).overlaps_float(FRect::from_rect(platform)), position, false, false)
                    } else {
                        None
                    };
                    Hazard::Static(StaticSpinner {
                        id,
                        position,
                        style,
                        color,
                        attachment,
                        mover_enabled: true,
                        visible: false,
                        established: false,
                        collidable: true,
                        interval_offset,
                        random_seed,
                        removed: false,
                    })
                }
                "rotateSpinner" => {
                    if result.spinner_style() == SpinnerStyle::Dust {
                        dust_graphic_draws(&mut random, false);
                    } else if result.spinner_style() == SpinnerStyle::Star {
                        random.below(3);
                    }
                    let Some(node) = entity.nodes.first() else {
                        return Err(error("rotateSpinner needs a center node"));
                    };
                    let center = place(*node);
                    let angle = wrap_angle(angle_between(center, position));
                    let rotation = percent(angle, -std::f32::consts::FRAC_PI_2, 4.712_389);
                    let length = distance(position, center);
                    let position = add(center, angle_vector(spinner_angle(rotation), length));
                    let attachment = Attachment::find(world, center, |at, platform| point_in_rect(at, platform), center, false, false);
                    Hazard::Rotate(RotateSpinner {
                        id,
                        style: result.spinner_style(),
                        center,
                        position,
                        length,
                        rotation,
                        clockwise: flag("clockwise"),
                        moving: true,
                        falling: false,
                        attachment,
                        mover_enabled: true,
                        removed: false,
                    })
                }
                "trackSpinner" => {
                    if result.spinner_style() == SpinnerStyle::Dust {
                        dust_graphic_draws(&mut random, false);
                    }
                    let color = if result.spinner_style() == SpinnerStyle::Star {
                        random.below(3)
                    } else {
                        0
                    };
                    let Some(node) = entity.nodes.first() else {
                        return Err(error("trackSpinner needs an end node"));
                    };
                    let end = place(*node);
                    let percent = if flag("startCenter") { 0.5 } else { 0.0 };
                    Hazard::Track(TrackSpinner {
                        id,
                        style: result.spinner_style(),
                        start: position,
                        end,
                        position: lerp_point(position, end, sine_in_out(percent)),
                        speed: TrackSpeed::parse(entity.attributes.text("speed")),
                        percent,
                        up: true,
                        pause: 0.0,
                        moving: true,
                        has_started: false,
                        trail: false,
                        color,
                    })
                }
                "crushBlock" => {
                    if entity.width <= 0 || entity.height <= 0 {
                        return Err(error("crushBlock needs positive dimensions"));
                    }
                    let area = rect(position.x as i32, position.y as i32, entity.width, entity.height);
                    let platform = world.add_solid(area);
                    let chill_out = flag("chillout");
                    Hazard::Crush(CrushBlock {
                        id,
                        platform,
                        axes: CrushAxes::parse(entity.attributes.text("axes")),
                        chill_out,
                        giant: chill_out && entity.width >= 48 && entity.height >= 48,
                        can_activate: true,
                        direction: Vec2::ZERO,
                        phase: CrushPhase::Idle,
                        speed: 0.0,
                        slowing: false,
                        return_stack: Vec::new(),
                        waypoint_sound_delay: 0.0,
                        removed: false,
                    })
                }
                "risingLava" => {
                    let intro = flag("intro");
                    Hazard::Rising(RisingLava {
                        id,
                        x: room_rect.x as f32 - 10.0,
                        y: room_rect.bottom() as f32 + 16.0,
                        intro,
                        waiting: intro || player.is_some_and(|player| player.just_respawned),
                        delay: 0.0,
                        assist_from_y: None,
                        cold: core_mode == CoreMode::Cold,
                        color_lerp: 0.0,
                    })
                }
                "sandwichLava" => Hazard::Sandwich(SandwichLava {
                    id,
                    x: room_rect.x as f32 - 10.0,
                    start_x: position.x,
                    room_bottom: room_rect.bottom() as f32,
                    y: room_rect.bottom() as f32 - 10.0,
                    waiting: player.is_some_and(|player| player.just_respawned || player.position.x < position.x),
                    leaving: false,
                    leave_timer: 0.0,
                    delay: 0.0,
                    assist: None,
                    cold: core_mode == CoreMode::Cold,
                    color_lerp: 0.0,
                    top_offset: if non_respawn_intro { -420.0 } else { -360.0 },
                    bottom_offset: if non_respawn_intro { 60.0 } else { 0.0 },
                    removed: false,
                }),
                "iceBlock" | "fireBarrier" => {
                    if entity.width <= 4 || entity.height <= 5 {
                        return Err(error("core barrier is too small for its solid"));
                    }
                    let kind = if entity.name == "iceBlock" { HazardKind::IceBlock } else { HazardKind::FireBarrier };
                    let area = rect(position.x as i32, position.y as i32, entity.width, entity.height);
                    let platform = world.add_solid(rect(area.x + 2, area.y + 3, area.width - 4, area.height - 5));
                    let active = match kind {
                        HazardKind::IceBlock => core_mode == CoreMode::Cold,
                        _ => core_mode == CoreMode::Hot,
                    };
                    world.platform_mut(platform).expect("new platform").collidable = active;
                    Hazard::Barrier(Barrier { id, kind, area, platform, active })
                }
                "triggerSpikesUp" | "triggerSpikesDown" | "triggerSpikesLeft" | "triggerSpikesRight" => {
                    let direction = match entity.name.as_str() {
                        "triggerSpikesUp" => Direction::Up,
                        "triggerSpikesDown" => Direction::Down,
                        "triggerSpikesLeft" => Direction::Left,
                        _ => Direction::Right,
                    };
                    let size = match direction {
                        Direction::Up | Direction::Down => entity.width,
                        Direction::Left | Direction::Right => entity.height,
                    };
                    if size <= 0 || size % 4 != 0 {
                        return Err(error("trigger spikes need a positive size divisible by four"));
                    }
                    let attachment = Attachment::find(
                        world,
                        position,
                        |at, platform| trigger_area_float(at, direction, size).overlaps(FRect::from_rect(platform)),
                        direction.attachment_probe(position),
                        direction == Direction::Up,
                        true,
                    );
                    let spikes = (0..size / 4)
                        .map(|_| {
                            random.unit();
                            random.below(8);
                            let out_distance = [3, 4, 6][random.below(3)];
                            random.below(3);
                            let tentacle_frame = random.unit() * 8.0;
                            TriggerSpike {
                                triggered: false,
                                delay: 0.0,
                                extension: 0.0,
                                rotation: 0.0,
                                tentacle_frame,
                                out_distance,
                            }
                        })
                        .collect();
                    Hazard::Trigger(TriggerSpikes { id, position, direction, size, spikes, attachment, mover_enabled: true, removed: false })
                }
                _ => continue,
            };
            result.hazards.push(hazard);
        }
        // TrackSpinner.Awake calls OnTrackStart before the first update. Blade
        // and star variants only announce subsequent starts, so no effects are
        // lost by doing this during load.
        for hazard in &mut result.hazards {
            if let Hazard::Track(spinner) = hazard {
                spinner.has_started = true;
                spinner.trail = true;
                if spinner.style == SpinnerStyle::Star {
                    spinner.color = (spinner.color + 1) % 3;
                }
            }
        }
        Ok(result)
    }

    fn dust_style(&self) -> bool {
        self.area_id == 3 || (self.area_id == 7 && self.room_name.starts_with("d-"))
    }

    fn spinner_style(&self) -> SpinnerStyle {
        if self.area_id == 10 {
            SpinnerStyle::Star
        } else if self.dust_style() {
            SpinnerStyle::Dust
        } else {
            SpinnerStyle::Blade
        }
    }

    pub fn len(&self) -> usize {
        self.hazards.len()
    }

    pub fn is_empty(&self) -> bool {
        self.hazards.is_empty()
    }

    pub fn count(&self, kind: HazardKind) -> usize {
        self.hazards.iter().filter(|hazard| hazard.kind() == kind).count()
    }

    pub fn cold(&self) -> bool {
        self.core_mode == CoreMode::Cold
    }

    pub fn set_core_mode(&mut self, mode: CoreMode, world: &mut World, effects: &mut Vec<Effect>) {
        if mode == self.core_mode {
            return;
        }
        self.core_mode = mode;
        for hazard in &mut self.hazards {
            match hazard {
                Hazard::Barrier(barrier) => {
                    let active = match barrier.kind {
                        HazardKind::IceBlock => mode == CoreMode::Cold,
                        _ => mode == CoreMode::Hot,
                    };
                    if active != barrier.active {
                        barrier.active = active;
                        if let Some(platform) = world.platform_mut(barrier.platform) {
                            platform.collidable = active;
                        }
                        if !active {
                            effects.push(Effect::Particles {
                                kind: ParticleKind::LavaDeactivate,
                                position: center_of(barrier.area),
                                direction: (0.0, 0.0),
                                count: (barrier.area.width * barrier.area.height / 16).max(0) as u32,
                            });
                        }
                        if barrier.kind == HazardKind::FireBarrier {
                            effects.push(Effect::SoundLoop {
                                entity_id: barrier.id,
                                event: active.then_some("event:/env/local/09_core/lavagate_idle"),
                                position: center_of(barrier.area),
                                parameters: Vec::new(),
                            });
                        }
                    }
                }
                Hazard::Static(spinner) if spinner.style == SpinnerStyle::Crystal && self.area_id == 9 => {
                    if spinner.color == CrystalColor::Blue && mode == CoreMode::Hot {
                        spinner.color = CrystalColor::Red;
                    } else if spinner.color == CrystalColor::Red && mode == CoreMode::Cold {
                        spinner.color = CrystalColor::Blue;
                    }
                }
                Hazard::Rising(lava) => lava.cold = mode == CoreMode::Cold,
                Hazard::Sandwich(lava) => lava.cold = mode == CoreMode::Cold,
                _ => {}
            }
        }
    }

    pub fn platform_id(&self, entity_id: i32) -> Option<PlatformId> {
        self.hazards.iter().find_map(|hazard| match hazard {
            Hazard::Crush(block) if block.id == entity_id => Some(block.platform),
            Hazard::Barrier(barrier) if barrier.id == entity_id => Some(barrier.platform),
            _ => None,
        })
    }

    /// Applies Platform.DisableStaticMovers/EnableStaticMovers. Destruction is
    /// observed from `World` during update because the platform owns that event.
    pub fn set_platform_collidable(&mut self, platform: PlatformId, enabled: bool) {
        for hazard in &mut self.hazards {
            let (attachment, mover_enabled) = match hazard {
                Hazard::Static(spinner) => (&spinner.attachment, &mut spinner.mover_enabled),
                Hazard::Rotate(spinner) => (&spinner.attachment, &mut spinner.mover_enabled),
                Hazard::Trigger(spikes) => (&spikes.attachment, &mut spikes.mover_enabled),
                _ => continue,
            };
            if attachment.is_some_and(|attachment| attachment.platform == platform) {
                *mover_enabled = enabled;
            }
        }
    }

    /// Contact runs in map order and stops at the first lethal effect. The
    /// integrator applies that effect to `Player::die` before the next tick;
    /// nonlethal invincible contact must not hide later player colliders.
    pub fn touch(&mut self, player: &PlayerView, effects: &mut Vec<Effect>) {
        if !player.living() {
            return;
        }
        for index in 0..self.hazards.len() {
            let lethal = !player.invincible;
            let direction = match &mut self.hazards[index] {
                Hazard::Static(spinner) => {
                    let active = spinner.mover_enabled && spinner.collidable && (spinner.style == SpinnerStyle::Dust || spinner.visible);
                    if active && spinner_collider(spinner.position).overlaps(player.hurtbox) {
                        Some(sub(player.position, spinner.position))
                    } else {
                        None
                    }
                }
                Hazard::Rotate(spinner) => {
                    if spinner.mover_enabled && circle_overlaps(spinner.position, SPINNER_RADIUS, player.hurtbox) {
                        Some(sub(player.position, spinner.position))
                    } else {
                        None
                    }
                }
                Hazard::Track(spinner) => {
                    if spinner_collider(spinner.position).overlaps(player.hurtbox) {
                        Some(sub(player.position, spinner.position))
                    } else {
                        None
                    }
                }
                Hazard::Rising(lava) => touch_rising_lava(lava, player, effects),
                Hazard::Sandwich(lava) => touch_sandwich_lava(lava, player, effects),
                Hazard::Barrier(barrier) if barrier.active => {
                    barrier.area.overlaps(player.hurtbox).then(|| sub(player.center, center_of(barrier.area)))
                }
                Hazard::Trigger(spikes) if spikes.mover_enabled => touch_trigger_spikes(spikes, player, effects),
                _ => None,
            };
            if let Some(direction) = direction {
                let hazard = &mut self.hazards[index];
                if lethal {
                    match hazard {
                        Hazard::Rotate(spinner) => spinner.moving = false,
                        Hazard::Track(spinner) => spinner.moving = false,
                        _ => {}
                    }
                }
                effects.push(Effect::Kill {
                    hazard: hazard.kind(),
                    entity_id: hazard.id(),
                    direction: safe_normalize(direction),
                    lethal,
                });
                if lethal {
                    return;
                }
            }
        }
    }

    pub fn update(
        &mut self,
        world: &mut World,
        tracked: Option<&PlayerView>,
        view: View,
        effects: &mut Vec<Effect>,
    ) {
        // RisingLava looks up the player even during respawn. Keep the
        // other hazards' active-player checks separate from that lookup.
        let player = tracked.filter(|player| player.living());
        self.time += DELTA;
        for index in 0..self.hazards.len() {
            match &mut self.hazards[index] {
                Hazard::Static(spinner) if spinner.mover_enabled => update_static(spinner, self.time, player, view, world),
                Hazard::Rotate(spinner) if spinner.mover_enabled => update_rotate(spinner, self.time, self.room, world, effects),
                Hazard::Track(spinner) => update_track(spinner, self.time, effects),
                Hazard::Crush(block) => update_crush(block, world, self.room, self.time, effects),
                Hazard::Rising(lava) => update_rising_lava(lava, tracked, view, self.time, effects),
                Hazard::Sandwich(lava) => update_sandwich_lava(lava, player, view, self.time, effects),
                Hazard::Barrier(_) => {}
                Hazard::Trigger(spikes) if spikes.mover_enabled => update_trigger_spikes(spikes, player, world, effects),
                _ => {}
            }
        }
        self.hazards.retain(|hazard| !hazard.removed());
    }

    /// A tick of a room change, for the crystals of the room that comes in. They carry
    /// `Tags.TransitionUpdate`; dust and blades do not, and stand still. Call it before the
    /// view and the player move.
    ///
    /// `clock` is the level's, which runs through the change. The hazards' own clock stays
    /// where it is, so that no beat after the change moves.
    pub fn update_transition(
        &mut self,
        world: &World,
        player: Option<&PlayerView>,
        view: View,
        clock: f32,
    ) {
        for hazard in &mut self.hazards {
            if let Hazard::Static(spinner) = hazard
                && spinner.style == SpinnerStyle::Crystal
                && spinner.mover_enabled
            {
                update_static(spinner, clock, player, view, world);
            }
        }
        self.hazards.retain(|hazard| !hazard.removed());
    }

    /// Breaks crystals for a scene: the first that touches `within`, or all of
    /// them. Those in view are heard. Returns whether any broke.
    pub fn break_crystals(&mut self, within: Option<Rect>, view: View, effects: &mut Vec<Effect>) -> bool {
        let mut broke = false;
        for hazard in &mut self.hazards {
            let Hazard::Static(spinner) = hazard else {
                continue;
            };
            if within.is_some_and(|area| !spinner.collidable || !spinner_collider(spinner.position).overlaps(area)) {
                continue;
            }
            spinner.removed = true;
            broke = true;
            if view.contains_spinner(spinner.position) {
                effects.push(Effect::Sound {
                    event: "event:/game/06_reflection/fall_spike_smash",
                    position: spinner.position,
                    parameters: Vec::new(),
                });
            }
            if within.is_some() {
                break;
            }
        }
        self.hazards.retain(|hazard| !hazard.removed());
        broke
    }

    /// `direction` is the player's dash direction. The block attacks the other
    /// way. Returns false when the original would use a normal collision.
    pub fn dashed_into(&mut self, platform: PlatformId, direction: (i32, i32), world: &mut World, effects: &mut Vec<Effect>) -> bool {
        let Some(index) = self.hazards.iter().position(|hazard| matches!(hazard, Hazard::Crush(block) if block.platform == platform)) else {
            return false;
        };
        let Hazard::Crush(block) = &mut self.hazards[index] else { unreachable!() };
        let attack = vec2(-direction.0 as f32, -direction.1 as f32);
        if !can_activate_crush(block, attack) {
            return false;
        }
        let position = world.platform(platform).map_or(pt(0.0, 0.0), |platform| pt(platform.rect.x as f32, platform.rect.y as f32));
        let center = world.platform(platform).map_or(position, |platform| center_of(platform.rect));
        if let Some(platform) = world.platform_mut(platform) {
            platform.remainder = [0.0; 2];
        }
        activate_crush(block, attack, position, center, effects);
        effects.push(Effect::DashRebound { entity_id: block.id, direction });
        true
    }

    pub fn ledge_blocked(&self, area: Rect, player: Hitbox, facing: Facing) -> bool {
        self.hazards.iter().any(|hazard| match hazard {
            Hazard::Static(spinner) => {
                spinner.mover_enabled
                    && spinner.collidable
                    && (spinner.style == SpinnerStyle::Dust || spinner.visible)
                    && spinner_collider(spinner.position).overlaps(area)
            }
            Hazard::Rotate(_) | Hazard::Track(_) => false,
            Hazard::Trigger(spikes) => {
                spikes.mover_enabled
                    && trigger_area_float_at(spikes).overlaps(FRect::from_rect(area))
                    && trigger_ledges(spikes, player, facing)
            }
            _ => false,
        })
    }

    /// Only trigger spikes have `SafeGroundBlocker`; spinners do not.
    pub fn safe_ground_blocked(&self, hitbox: Rect) -> bool {
        self.hazards.iter().any(|hazard| match hazard {
            Hazard::Trigger(spikes) => {
                spikes.mover_enabled
                    && spikes.direction != Direction::Down
                    && trigger_area_float_at(spikes).overlaps(FRect::from_rect(hitbox))
            }
            _ => false,
        })
    }

    pub fn spinner_positions(&self) -> impl Iterator<Item = (i32, HazardKind, Point, bool)> + '_ {
        self.hazards.iter().filter_map(|hazard| match hazard {
            Hazard::Static(h) => Some((
                h.id,
                HazardKind::Spinner,
                h.position,
                h.mover_enabled && h.collidable && (h.style == SpinnerStyle::Dust || h.visible),
            )),
            Hazard::Rotate(h) => Some((h.id, HazardKind::RotateSpinner, h.position, h.mover_enabled && h.moving)),
            Hazard::Track(h) => Some((h.id, HazardKind::TrackSpinner, h.position, h.moving)),
            _ => None,
        })
    }

    pub fn lava_y(&self, entity_id: i32) -> Option<f32> {
        self.hazards.iter().find_map(|hazard| match hazard {
            Hazard::Rising(lava) if lava.id == entity_id => Some(lava.y),
            Hazard::Sandwich(lava) if lava.id == entity_id => Some(lava.y),
            _ => None,
        })
    }

    pub fn trigger_extensions(&self, entity_id: i32) -> Option<&[TriggerSpike]> {
        self.hazards.iter().find_map(|hazard| match hazard {
            Hazard::Trigger(spikes) if spikes.id == entity_id => Some(spikes.spikes.as_slice()),
            _ => None,
        })
    }

    pub fn leave_sandwich_lava(&mut self, entity_id: i32) {
        for hazard in &mut self.hazards {
            if let Hazard::Sandwich(lava) = hazard
                && lava.id == entity_id
            {
                lava.leaving = true;
                lava.leave_timer = 2.0;
            }
        }
    }

    /// A lookout sends the sandwich back to the middle until control returns.
    pub(crate) fn wait_for_lookout(&mut self) {
        for hazard in &mut self.hazards {
            if let Hazard::Sandwich(lava) = hazard {
                lava.waiting = true;
                break;
            }
        }
    }

    /// The lava of the room before comes along, unless it is leaving. In the original it
    /// takes the place of this room's own and waits again, wherever the player comes in
    /// (`SandwichLava.Awake`). One that nobody brings waits only before its line.
    pub fn bring_sandwich_lava(&mut self, before: &Hazards) {
        let comes_along = |it: &Hazard| matches!(it, Hazard::Sandwich(lava) if !lava.leaving);
        if before.hazards.iter().any(comes_along) {
            for hazard in &mut self.hazards {
                if let Hazard::Sandwich(lava) = hazard {
                    lava.waiting = true;
                }
            }
        }
    }
}

/// One of the lava's boxes. Its edges stay fractional, as in `Hitbox.Intersects`:
/// casting them to whole pixels cuts towards zero, which in rooms above the
/// map's origin puts the lava up to a pixel too low.
fn lava_area(x: f32, y: f32) -> FRect {
    FRect::new(x, y, 340.0, 120.0)
}

fn touch_rising_lava(lava: &mut RisingLava, player: &PlayerView, effects: &mut Vec<Effect>) -> Option<Vec2> {
    if !lava_area(lava.x, lava.y).overlaps(FRect::from_rect(player.hurtbox)) {
        return None;
    }
    if !player.invincible {
        return Some(vec2(0.0, -1.0));
    }
    if lava.delay <= 0.0 {
        lava.delay = 0.5;
        lava.assist_from_y = Some((lava.y, 0.0, 0.4));
        effects.push(Effect::LavaBoost {
            entity_id: lava.id,
            vertical_speed: -200.0,
            refill_dash: true,
        });
        effects.push(Effect::Sound {
            event: "event:/game/general/assist_screenbottom",
            position: player.position,
            parameters: Vec::new(),
        });
    }
    None
}

fn touch_sandwich_lava(lava: &mut SandwichLava, player: &PlayerView, effects: &mut Vec<Effect>) -> Option<Vec2> {
    if lava.waiting || lava.leaving {
        return None;
    }
    let hurtbox = FRect::from_rect(player.hurtbox);
    let bottom = lava_area(lava.x, lava.y);
    let top = lava_area(lava.x, lava.y - 280.0);
    if !bottom.overlaps(hurtbox) && !top.overlaps(hurtbox) {
        return None;
    }
    if !player.invincible {
        return Some(vec2(0.0, -1.0));
    }
    if lava.delay <= 0.0 {
        lava.delay = 0.5;
        let down = player.position.y > lava.y - 32.0;
        let direction = if down { 1.0 } else { -1.0 };
        lava.assist = Some((lava.y, 0.0, 0.4, direction * 48.0));
        effects.push(Effect::LavaBoost {
            entity_id: lava.id,
            vertical_speed: -direction * 200.0,
            refill_dash: down,
        });
        effects.push(Effect::Sound {
            event: "event:/game/general/assist_screenbottom",
            position: player.position,
            parameters: Vec::new(),
        });
    }
    None
}

fn touch_trigger_spikes(spikes: &mut TriggerSpikes, player: &PlayerView, effects: &mut Vec<Effect>) -> Option<Vec2> {
    if !trigger_area_float_at(spikes).overlaps(FRect::from_rect(player.hurtbox)) {
        return None;
    }
    let (mut min, mut max) = trigger_player_indices(spikes, player, player.hurtbox);
    if max < 0 || min >= spikes.spikes.len() as i32 {
        return None;
    }
    min = min.max(0);
    max = max.min(spikes.spikes.len() as i32 - 1);
    for index in min..=max {
        let spike = &mut spikes.spikes[index as usize];
        if !spike.triggered {
            spike.triggered = true;
            spike.delay = TRIGGER_DELAY;
            effects.push(Effect::Sound {
                event: "event:/game/03_resort/fluff_tendril_touch",
                position: trigger_spike_position(spikes, index as usize),
                parameters: Vec::new(),
            });
        } else if spike.extension >= 1.0 {
            return Some(spikes.direction.vector());
        }
    }
    None
}

fn update_static(
    spinner: &mut StaticSpinner,
    time: f32,
    player: Option<&PlayerView>,
    view: View,
    world: &World,
) {
    if let Some(attachment) = spinner.attachment {
        let Some(position) = attachment.position(world) else {
            // Only crystal installs OnDestroy = RemoveSelf. Dust's default
            // StaticMover destruction removes the entity as well.
            spinner.removed = true;
            return;
        };
        spinner.position = position;
    }
    let in_view = match spinner.style {
        SpinnerStyle::Dust => view.contains_dust(spinner.position),
        _ => view.contains_spinner(spinner.position),
    };
    if spinner.style == SpinnerStyle::Dust {
        // DustGraphic establishes only in view. Until then its entity remains
        // fully collidable; afterwards the same 128px gate as crystal applies.
        if in_view && !spinner.established {
            // PushRandom(randomSeed) isolates sprite-generation draws. Four
            // nodes consume two texture choices and one rotation each; eye
            // setup then consumes a coroutine and a texture choice.
            let mut random = Random::new(spinner.random_seed);
            for _ in 0..4 {
                random.below(8);
                random.below(8);
                random.unit();
            }
            random.unit();
            random.below(8);
            spinner.established = true;
        }
        if spinner.established && calc::scene_interval_from(time, DELTA, 0.05, spinner.interval_offset) {
            spinner.collidable = player.is_some_and(|player| {
                (player.position.x - spinner.position.x).abs() < 128.0
                    && (player.position.y - spinner.position.y).abs() < 128.0
            });
        }
        return;
    }
    if !spinner.visible {
        spinner.collidable = false;
        if in_view {
            spinner.visible = true;
        }
        return;
    }
    if calc::scene_interval_from(time, DELTA, 0.25, spinner.interval_offset) && !in_view {
        spinner.visible = false;
    }
    if calc::scene_interval_from(time, DELTA, 0.05, spinner.interval_offset) {
        spinner.collidable = player.is_some_and(|player| {
            (player.position.x - spinner.position.x).abs() < 128.0
                && (player.position.y - spinner.position.y).abs() < 128.0
        });
    }
}

fn update_rotate(
    spinner: &mut RotateSpinner,
    time: f32,
    room: Rect,
    world: &World,
    effects: &mut Vec<Effect>,
) {
    if let Some(attachment) = spinner.attachment {
        match attachment.position(world) {
            Some(position) => {
                let delta = sub(position, spinner.center);
                spinner.center = position;
                spinner.position = add(spinner.position, delta);
            }
            None => {
                spinner.falling = true;
                spinner.attachment = None;
            }
        }
    }
    if spinner.moving {
        if spinner.clockwise {
            spinner.rotation = (spinner.rotation - DELTA / ROTATION_TIME + 1.0) % 1.0;
        } else {
            spinner.rotation = (spinner.rotation + DELTA / ROTATION_TIME) % 1.0;
        }
        spinner.position = add(spinner.center, angle_vector(spinner_angle(spinner.rotation), spinner.length));
    }
    if spinner.falling {
        // OnDestroy moves only the center. A stopped spinner therefore keeps
        // its world position; a moving one was already recomputed above.
        spinner.center.y += 160.0 * DELTA;
        if spinner.position.y > room.bottom() as f32 + 32.0 {
            spinner.removed = true;
        }
    }
    let trail = match spinner.style {
        SpinnerStyle::Star => spinner.moving.then_some((0.03, ParticleKind::StarTrail, 1, 3.0)),
        SpinnerStyle::Dust => spinner.moving.then_some((0.02, ParticleKind::DustMove, 1, 4.0)),
        // BladeRotateSpinner emits even when a death stopped its movement.
        _ => Some((0.04, ParticleKind::BladeTrail, 2, 3.0)),
    };
    if let Some((interval, kind, count, range)) = trail
        && calc::scene_interval(time, DELTA, interval)
    {
        effects.push(Effect::Particles {
            kind,
            position: spinner.position,
            direction: (range, range),
            count,
        });
    }
}

fn update_track(spinner: &mut TrackSpinner, time: f32, effects: &mut Vec<Effect>) {
    // The base TrackSpinner returns early when stopped or paused, but each
    // derived Update still runs its own particle emission afterwards.
    if spinner.moving {
        if spinner.pause > 0.0 {
            spinner.pause -= DELTA;
            if spinner.pause <= 0.0 {
                track_start(spinner, effects);
            }
        } else {
            spinner.percent = approach(spinner.percent, if spinner.up { 1.0 } else { 0.0 }, DELTA / TRACK_MOVES[spinner.speed as usize]);
            spinner.position = lerp_point(spinner.start, spinner.end, sine_in_out(spinner.percent));
            if (spinner.up && spinner.percent == 1.0) || (!spinner.up && spinner.percent == 0.0) {
                spinner.up = !spinner.up;
                spinner.pause = TRACK_PAUSES[spinner.speed as usize];
                if matches!(spinner.style, SpinnerStyle::Blade | SpinnerStyle::Star) {
                    spinner.trail = false;
                }
            }
        }
    }
    let trail = match spinner.style {
        SpinnerStyle::Star => (0.03, ParticleKind::StarTrail, 1, 3.0),
        SpinnerStyle::Dust => (0.02, ParticleKind::DustMove, 1, 4.0),
        _ => (0.04, ParticleKind::BladeTrail, 2, 3.0),
    };
    let emitting = match spinner.style {
        SpinnerStyle::Dust => spinner.moving && spinner.pause < 0.0,
        _ => spinner.trail,
    };
    if emitting && calc::scene_interval(time, DELTA, trail.0) {
        effects.push(Effect::Particles {
            kind: trail.1,
            position: spinner.position,
            direction: (trail.3, trail.3),
            count: trail.2,
        });
    }
}

fn track_start(spinner: &mut TrackSpinner, effects: &mut Vec<Effect>) {
    if spinner.style == SpinnerStyle::Star {
        spinner.color = (spinner.color + 1) % 3;
    }
    if spinner.has_started && matches!(spinner.style, SpinnerStyle::Blade | SpinnerStyle::Star) {
        effects.push(Effect::Sound {
            event: "event:/game/05_mirror_temple/bladespinner_spin",
            position: spinner.position,
            parameters: Vec::new(),
        });
    }
    spinner.has_started = true;
    spinner.trail = true;
}

fn can_activate_crush(block: &CrushBlock, direction: Vec2) -> bool {
    if block.giant && direction.x <= 0.0 {
        return false;
    }
    block.can_activate && block.direction != direction && block.axes.allows(direction)
}

const CRUSH_LOOP: &str = "event:/game/06_reflection/crushblock_move_loop";

pub(crate) fn loop_for_save(event: &'static str, name: &str) -> &'static str {
    if event == CRUSH_LOOP
        && name
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("FWAHAHA"))
    {
        "event:/game/06_reflection/crushblock_move_loop_covert"
    } else {
        event
    }
}

fn activate_crush(block: &mut CrushBlock, direction: Vec2, position: Point, center: Point, effects: &mut Vec<Effect>) {
    effects.push(Effect::Sound {
        event: "event:/game/06_reflection/crushblock_activate",
        position: center,
        parameters: Vec::new(),
    });
    effects.push(Effect::SoundLoop {
        entity_id: block.id,
        event: Some(CRUSH_LOOP),
        position: center,
        parameters: Vec::new(),
    });
    effects.push(Effect::Particles {
        kind: ParticleKind::CrushActivate,
        position: center,
        direction: (direction.x, direction.y),
        count: 2,
    });
    block.direction = direction;
    block.can_activate = false;
    block.phase = CrushPhase::StartAttack;
    block.speed = 0.0;
    block.slowing = false;
    if block.return_stack.last().is_none_or(|last| last.direction != direction && last.direction != scale(direction, -1.0)) {
        block.return_stack.push(ReturnState { from: position, direction });
    }
}

fn update_crush(block: &mut CrushBlock, world: &mut World, room: Rect, time: f32, effects: &mut Vec<Effect>) {
    if block.removed {
        return;
    }
    let Some(from) = world.platform(block.platform).map(|platform| platform.rect) else {
        block.removed = true;
        return;
    };
    let center = center_of(from);
    if block.direction == Vec2::ZERO {
        world.platform_mut(block.platform).expect("platform above").lift_speed = [0.0; 2];
    }
    match block.phase {
        CrushPhase::Idle | CrushPhase::Finished => return,
        CrushPhase::StartAttack => {
            // The first coroutine update yields the wait. Only later updates count it down.
            effects.push(Effect::Rumble { strong: true });
            block.phase = CrushPhase::Wait(0.4);
            return;
        }
        CrushPhase::Wait(left) => {
            if left > 0.0 {
                block.phase = CrushPhase::Wait(left - DELTA);
                return;
            }
            if !block.chill_out {
                block.can_activate = true;
            }
            block.phase = CrushPhase::Attacking;
        }
        CrushPhase::ImpactWait(left) => {
            if left > 0.0 {
                block.phase = CrushPhase::ImpactWait(left - DELTA);
                return;
            }
            if block.chill_out {
                block.phase = CrushPhase::Finished;
                return;
            }
            block.phase = CrushPhase::ReturnYield;
            block.speed = 0.0;
        }
        CrushPhase::WaypointWait(left) => {
            if left > 0.0 {
                block.phase = CrushPhase::WaypointWait(left - DELTA);
                return;
            }
            block.phase = CrushPhase::Returning;
        }
        CrushPhase::ReturnYield => {
            // The return loop starts with `yield return null`.
            block.phase = CrushPhase::Returning;
            return;
        }
        CrushPhase::Attacking | CrushPhase::Returning => {}
    }

    if block.phase == CrushPhase::Attacking {
        let slow = block.chill_out && (block.slowing || solid_ahead(world, from, block.direction, 256));
        if slow && !block.slowing {
            block.slowing = true;
            effects.push(Effect::SoundLoop {
                entity_id: block.id,
                event: None,
                position: center,
                parameters: Vec::new(),
            });
        }
        let target = if slow { 24.0 } else { CRUSH_SPEED };
        let acceleration = if slow { CRUSH_ACCEL * 0.25 } else { CRUSH_ACCEL };
        block.speed = approach(block.speed, target, acceleration * DELTA);
        let axis = if block.direction.x == 0.0 { Axis::Y } else { Axis::X };
        let sign = if axis == Axis::X { block.direction.x } else { block.direction.y };
        let hit = move_crush(world, block, from, axis, block.speed * sign * DELTA, block.speed * sign, room, effects);
        let current = world.platform(block.platform).map_or(from, |platform| platform.rect);
        if current.y >= room.bottom() + 32 {
            world.remove(block.platform);
            block.removed = true;
            return;
        }
        if hit {
            let impact_direction = block.direction;
            block.direction = Vec2::ZERO;
            block.phase = CrushPhase::ImpactWait(0.4);
            effects.push(Effect::Sound {
                event: "event:/game/06_reflection/crushblock_impact",
                position: center_of(current),
                parameters: Vec::new(),
            });
            effects.push(Effect::Shake {
                direction: (impact_direction.x, impact_direction.y),
                seconds: 0.4,
            });
            effects.push(Effect::Rumble { strong: false });
            effects.push(Effect::SoundLoop {
                entity_id: block.id,
                event: None,
                position: center_of(current),
                parameters: Vec::new(),
            });
            if !block.chill_out {
                effects.push(Effect::SoundLoop {
                    entity_id: block.id,
                    event: Some("event:/game/06_reflection/crushblock_return_loop"),
                    position: center_of(current),
                    parameters: Vec::new(),
                });
            }
        } else if calc::scene_interval(time, DELTA, 0.02) {
            effects.push(Effect::Particles {
                kind: ParticleKind::CrushCrushing,
                position: center_of(current),
                direction: (block.direction.x, block.direction.y),
                count: 1,
            });
        }
        return;
    }

    if block.phase == CrushPhase::Returning {
        let Some(waypoint) = block.return_stack.last().copied() else {
            block.phase = CrushPhase::Finished;
            return;
        };
        block.speed = approach(block.speed, RETURN_SPEED, RETURN_ACCEL * DELTA);
        block.waypoint_sound_delay -= DELTA;
        let platform = world.platform(block.platform).expect("platform above");
        let exact = pt(
            platform.rect.x as f32 + platform.remainder[0],
            platform.rect.y as f32 + platform.remainder[1],
        );
        let mut target = exact;
        if waypoint.direction.x != 0.0 {
            target.x = approach(exact.x, waypoint.from.x, block.speed * DELTA);
        }
        if waypoint.direction.y != 0.0 {
            target.y = approach(exact.y, waypoint.from.y, block.speed * DELTA);
        }
        move_crush_to(world, block.platform, from, target, effects);
        let now = world.platform(block.platform).expect("platform above");
        let now_exact = pt(now.rect.x as f32 + now.remainder[0], now.rect.y as f32 + now.remainder[1]);
        let arrived = (waypoint.direction.x == 0.0 || now_exact.x == waypoint.from.x)
            && (waypoint.direction.y == 0.0 || now_exact.y == waypoint.from.y);
        if arrived {
            block.speed = 0.0;
            block.return_stack.pop();
            if block.return_stack.is_empty() {
                effects.push(Effect::SoundLoop {
                    entity_id: block.id,
                    event: None,
                    position: center_of(now.rect),
                    parameters: Vec::new(),
                });
                if block.waypoint_sound_delay <= 0.0 {
                    effects.push(Effect::Sound {
                        event: "event:/game/06_reflection/crushblock_rest",
                        position: center_of(now.rect),
                        parameters: Vec::new(),
                    });
                }
                block.phase = CrushPhase::Finished;
            } else {
                if block.waypoint_sound_delay <= 0.0 {
                    effects.push(Effect::Sound {
                        event: "event:/game/06_reflection/crushblock_rest_waypoint",
                        position: center_of(now.rect),
                        parameters: Vec::new(),
                    });
                }
                block.waypoint_sound_delay = 0.1;
                block.phase = CrushPhase::WaypointWait(0.2);
            }
        }
    }
}

fn solid_ahead(world: &World, area: Rect, direction: Vec2, distance: i32) -> bool {
    let probe = rect(
        area.x + direction.x as i32 * distance,
        area.y + direction.y as i32 * distance,
        area.width,
        area.height,
    );
    // CrushBlock's chillout lookahead is specifically CollideCheck<SolidTiles>,
    // not a query against every platform.
    world.terrain().overlaps(probe)
}

fn move_crush(
    world: &mut World,
    block: &CrushBlock,
    from: Rect,
    axis: Axis,
    amount: f32,
    lift: f32,
    room: Rect,
    effects: &mut Vec<Effect>,
) -> bool {
    let sign = match axis {
        Axis::X => block.direction.x.signum() as i32,
        Axis::Y => block.direction.y.signum() as i32,
    };
    // Platform adds the fractional amount to its movement counter and rounds
    // before clamping that whole-pixel move to room bounds. Save the counter
    // adjustment so the blocked-movement primitive does not apply it twice.
    let (clamped, remainder, edge_hit) = {
        let platform = world.platform(block.platform).expect("platform exists");
        let movement = platform.remainder[axis as usize] + amount;
        let requested = movement.round_ties_even() as i32;
        let origin = match axis {
            Axis::X => platform.rect.x,
            Axis::Y => platform.rect.y,
        };
        let far = match axis {
            Axis::X => platform.rect.right(),
            Axis::Y => platform.rect.bottom(),
        };
        let (clamped, edge_hit) = match axis {
            Axis::X if origin + requested < room.x => (room.x - origin, true),
            Axis::X if far + requested > room.right() => (room.right() - far, true),
            Axis::Y if origin + requested < room.y => (room.y - origin, true),
            _ => (requested, false),
        };
        (clamped, movement - requested as f32, edge_hit)
    };
    world.platform_mut(block.platform).expect("platform exists").remainder[axis as usize] = 0.0;
    let (_, hit) = world.move_platform_until_blocked(block.platform, axis, clamped as f32, lift, &mut []);
    world.platform_mut(block.platform).expect("platform exists").remainder[axis as usize] = remainder;
    let mut current = world.platform(block.platform).expect("platform exists").rect;
    let mut blocked = edge_hit || hit.is_some();
    if blocked {
        let at_bound = match axis {
            Axis::X => (sign < 0 && current.x <= room.x) || (sign > 0 && current.right() >= room.right()),
            Axis::Y => sign < 0 && current.y <= room.y,
        };
        if at_bound {
            push_block_moved(effects, block.platform, from, current, axis, lift);
            return true;
        }
        for n in 1..=4 {
            for side in [1, -1] {
                let offset = match axis {
                    Axis::X => (sign, n * side),
                    Axis::Y => (n * side, sign),
                };
                let probe = current.offset(offset.0, offset.1);
                let other_hit = world.terrain().overlaps(probe)
                    || world.platforms().iter().any(|platform| {
                        platform.id != block.platform
                            && platform.collidable
                            && platform.kind == PlatformKind::Solid
                            && platform.rect.overlaps(probe)
                    });
                if !other_hit {
                    let perpendicular = if axis == Axis::X { Axis::Y } else { Axis::X };
                    let amount = if axis == Axis::X { offset.1 } else { offset.0 };
                    let _ = world.move_platform_exact(block.platform, perpendicular, amount, &mut []);
                    let _ = world.move_platform_exact(block.platform, axis, sign, &mut []);
                    current = world.platform(block.platform).expect("platform exists").rect;
                    push_block_moved(effects, block.platform, from, current, axis, lift);
                    return false;
                }
            }
        }
        blocked = true;
    }
    push_block_moved(effects, block.platform, from, current, axis, lift);
    blocked
}

fn move_crush_to(world: &mut World, id: PlatformId, from: Rect, target: Point, effects: &mut Vec<Effect>) {
    let platform = world.platform(id).expect("platform exists");
    let gap = [
        target.x - platform.rect.x as f32 - platform.remainder[0],
        target.y - platform.rect.y as f32 - platform.remainder[1],
    ];
    world.platform_mut(id).expect("platform above").lift_speed = [gap[0] / DELTA, gap[1] / DELTA];
    for (axis, amount) in [Axis::X, Axis::Y].into_iter().zip(gap) {
        let _ = world.move_platform(id, axis, amount, amount / DELTA, &mut []);
    }
    let to = world.platform(id).expect("platform exists").rect;
    if from != to {
        effects.push(Effect::BlockMoved {
            id,
            from,
            to,
            lift_speed: (gap[0] / DELTA, gap[1] / DELTA),
        });
    }
}

fn push_block_moved(effects: &mut Vec<Effect>, id: PlatformId, from: Rect, to: Rect, axis: Axis, lift: f32) {
    if from != to {
        effects.push(Effect::BlockMoved {
            id,
            from,
            to,
            lift_speed: match axis {
                Axis::X => (lift, 0.0),
                Axis::Y => (0.0, lift),
            },
        });
    }
}

fn update_rising_lava(lava: &mut RisingLava, player: Option<&PlayerView>, view: View, time: f32, effects: &mut Vec<Effect>) {
    lava.delay -= DELTA;
    lava.x = view.position.x;
    if let Some((from, elapsed, duration)) = &mut lava.assist_from_y {
        *elapsed += DELTA;
        let amount = cube_out((*elapsed / *duration).min(1.0));
        lava.y = *from + 48.0 * amount;
        if *elapsed >= *duration {
            lava.assist_from_y = None;
        }
    }
    // `Camera.Bottom` goes by the camera's floored position, unlike `Camera.Y`,
    // which `View::bottom` follows for the spinners.
    let center = view.position.y.floor() + view.size.1 - 12.0;
    if lava.waiting {
        if !lava.intro && player.is_some_and(|player| player.just_respawned) {
            lava.y = approach(lava.y, player.expect("checked above").position.y + 32.0, 32.0 * DELTA);
        }
        if (!lava.cold || !lava.intro) && !player.is_some_and(|player| player.just_respawned) {
            lava.waiting = false;
        }
    } else {
        if lava.y > center + 96.0 {
            lava.y = center + 96.0;
        }
        let multiplier = if lava.y <= center {
            clamped_map(center - lava.y, 0.0, 32.0, 1.0, 0.5)
        } else {
            clamped_map(lava.y - center, 0.0, 96.0, 1.0, 2.0)
        };
        if lava.delay <= 0.0 {
            lava.y += -30.0 * multiplier * DELTA;
        }
    }
    lava.color_lerp = approach(lava.color_lerp, if lava.cold { 1.0 } else { 0.0 }, DELTA * 4.0);
    if refresh_lava_sound(time) {
        effects.push(Effect::SoundLoop {
            entity_id: lava.id,
            event: Some("event:/game/09_core/rising_threat"),
            position: pt(view.position.x + 170.0, lava.y),
            parameters: vec![
                ("room_state", if lava.cold { 1.0 } else { 0.0 }),
                ("rising", if lava.waiting { 0.0 } else { 1.0 }),
            ],
        });
    }
}

fn update_sandwich_lava(lava: &mut SandwichLava, player: Option<&PlayerView>, view: View, time: f32, effects: &mut Vec<Effect>) {
    lava.delay -= DELTA;
    lava.x = view.position.x;
    if let Some((from, elapsed, duration, delta)) = &mut lava.assist {
        *elapsed += DELTA;
        lava.y = *from + *delta * cube_out((*elapsed / *duration).min(1.0));
        if *elapsed >= *duration {
            lava.assist = None;
        }
    }
    if lava.leaving {
        lava.leave_timer -= DELTA;
        if lava.leave_timer <= 0.0 {
            lava.removed = true;
        }
    }
    let center_y = lava.room_bottom - 10.0;
    if lava.waiting {
        lava.y = approach(lava.y, center_y, 128.0 * DELTA);
        if player.is_some_and(|player| player.position.x >= lava.start_x && !player.just_respawned && !player.dummy) {
            lava.waiting = false;
        }
    } else if !lava.leaving && lava.delay <= 0.0 {
        lava.y += (if lava.cold { 20.0 } else { -20.0 }) * DELTA;
    }
    lava.top_offset = approach(
        lava.top_offset,
        -360.0 + if lava.leaving { -512.0 } else { 0.0 },
        (if lava.leaving { 256.0 } else { 64.0 }) * DELTA,
    );
    lava.bottom_offset = approach(
        lava.bottom_offset,
        if lava.leaving { 512.0 } else { 0.0 },
        (if lava.leaving { 256.0 } else { 64.0 }) * DELTA,
    );
    lava.color_lerp = approach(lava.color_lerp, if lava.cold { 1.0 } else { 0.0 }, DELTA * 4.0);
    if refresh_lava_sound(time) {
        effects.push(Effect::SoundLoop {
            entity_id: lava.id,
            event: Some("event:/game/09_core/rising_threat"),
            position: pt(view.position.x + 170.0, lava.y),
            parameters: vec![
                ("room_state", if lava.cold { 1.0 } else { 0.0 }),
                ("rising", if lava.waiting { 0.0 } else { 1.0 }),
            ],
        });
    }
}

fn update_trigger_spikes(spikes: &mut TriggerSpikes, player: Option<&PlayerView>, world: &World, effects: &mut Vec<Effect>) {
    if let Some(attachment) = spikes.attachment {
        let Some(position) = attachment.position(world) else {
            spikes.removed = true;
            return;
        };
        spikes.position = position;
    }
    for index in 0..spikes.spikes.len() {
        let occupied = player.is_some_and(|player| trigger_player_check(spikes, player, index));
        let position = trigger_spike_position(spikes, index);
        let spike = &mut spikes.spikes[index];
        if spike.triggered {
            if spike.delay > 0.0 {
                spike.delay -= DELTA;
                if spike.delay <= 0.0 {
                    if occupied {
                        spike.delay = TRIGGER_RECHECK_DELAY;
                    } else {
                        effects.push(Effect::Sound {
                            event: "event:/game/03_resort/fluff_tendril_emerge",
                            position,
                            parameters: Vec::new(),
                        });
                    }
                }
            } else {
                spike.extension = approach(spike.extension, 1.0, 8.0 * DELTA);
            }
            spike.rotation += DELTA * 1.2;
        } else {
            spike.extension = approach(spike.extension, 0.0, 4.0 * DELTA);
            spike.tentacle_frame += DELTA * 12.0;
        }
    }
}

fn trigger_player_indices(spikes: &TriggerSpikes, player: &PlayerView, area: Rect) -> (i32, i32) {
    let allowed = match spikes.direction {
        Direction::Up => player.speed.y >= 0.0,
        Direction::Down => player.speed.y <= 0.0,
        Direction::Left => player.speed.x >= 0.0,
        Direction::Right => player.speed.x <= 0.0,
    };
    if !allowed {
        return (-1, -1);
    }
    match spikes.direction {
        Direction::Up | Direction::Down => (
            ((area.x as f32 - spikes.position.x) / 4.0) as i32,
            ((area.right() as f32 - spikes.position.x) / 4.0) as i32,
        ),
        Direction::Left | Direction::Right => (
            ((area.y as f32 - spikes.position.y) / 4.0) as i32,
            ((area.bottom() as f32 - spikes.position.y) / 4.0) as i32,
        ),
    }
}

fn trigger_player_check(spikes: &TriggerSpikes, player: &PlayerView, index: usize) -> bool {
    if !trigger_area_float_at(spikes).overlaps(FRect::from_rect(player.hitbox)) {
        return false;
    }
    let (min, max) = trigger_player_indices(spikes, player, player.hitbox);
    min <= index as i32 + 1 && max >= index as i32 - 1
}

fn trigger_ledges(spikes: &TriggerSpikes, player: Hitbox, facing: Facing) -> bool {
    let (near, far) = (player.top_left(), player.bottom_right());
    // UpSafeBlockCheck looks ahead even on a vertical dash correction.
    // SideSafeBlockCheck samples the player's height regardless of speed.
    let (start, end, origin) = match spikes.direction {
        Direction::Up => {
            let ahead = (8 * facing.sign()) as f32;
            (near.x + ahead, far.x + ahead, spikes.position.x)
        }
        Direction::Left | Direction::Right => (near.y, far.y, spikes.position.y),
        Direction::Down => return false,
    };
    // C# truncates both indices toward zero and includes the far edge.
    let first = ((start - origin) / 4.0) as i32;
    let last = ((end - origin) / 4.0) as i32;
    (first.max(0)..=last.min(spikes.spikes.len() as i32 - 1))
        .any(|i| spikes.spikes[i as usize].extension >= 1.0)
}

fn trigger_area_float(position: Point, direction: Direction, size: i32) -> FRect {
    match direction {
        Direction::Up => FRect::new(position.x, position.y - 4.0, size as f32, 4.0),
        Direction::Down => FRect::new(position.x, position.y, size as f32, 4.0),
        Direction::Left => FRect::new(position.x - 4.0, position.y, 4.0, size as f32),
        Direction::Right => FRect::new(position.x, position.y, 4.0, size as f32),
    }
}

fn trigger_area_float_at(spikes: &TriggerSpikes) -> FRect {
    trigger_area_float(spikes.position, spikes.direction, spikes.size)
}

fn trigger_spike_position(spikes: &TriggerSpikes, index: usize) -> Point {
    add(spikes.position, scale(spikes.direction.perpendicular(), (2 + index as i32 * 4) as f32))
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct FRect {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl FRect {
    fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self { x, y, width, height }
    }

    fn right(self) -> f32 {
        self.x + self.width
    }

    fn bottom(self) -> f32 {
        self.y + self.height
    }

    fn overlaps(self, other: Self) -> bool {
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }

    fn from_rect(area: Rect) -> Self {
        Self::new(area.x as f32, area.y as f32, area.width as f32, area.height as f32)
    }

    fn circle_overlaps(self, center: Point, radius: f32) -> bool {
        // Monocle first accepts a center inside the rectangle, then measures
        // distance to its edges. Clamping to the nearest point is equivalent.
        let dx = center.x - center.x.clamp(self.x, self.right());
        let dy = center.y - center.y.clamp(self.y, self.bottom());
        dx * dx + dy * dy < radius * radius
    }
}

#[derive(Clone, Copy, Debug)]
struct SpinnerCollider {
    center: Point,
    cross: FRect,
}

impl SpinnerCollider {
    fn overlaps(self, area: Rect) -> bool {
        let area = FRect::from_rect(area);
        area.circle_overlaps(self.center, SPINNER_RADIUS) || self.cross.overlaps(area)
    }

    fn overlaps_float(self, area: FRect) -> bool {
        area.circle_overlaps(self.center, SPINNER_RADIUS) || self.cross.overlaps(area)
    }
}

fn spinner_collider(position: Point) -> SpinnerCollider {
    SpinnerCollider {
        center: position,
        cross: FRect::new(position.x - 8.0, position.y - 3.0, 16.0, 4.0),
    }
}

fn point_in_rect(point: Point, area: Rect) -> bool {
    point.x >= area.x as f32
        && point.y >= area.y as f32
        && point.x < area.right() as f32
        && point.y < area.bottom() as f32
}

fn circle_overlaps(center: Point, radius: f32, area: Rect) -> bool {
    FRect::from_rect(area).circle_overlaps(center, radius)
}

fn player_rect(value: crate::player::Rect) -> Rect {
    rect(value.x, value.y, value.width, value.height)
}

fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
    Rect::new(x, y, width, height)
}

fn pt(x: f32, y: f32) -> Point {
    Point { x, y }
}

fn vec_point(value: Vec2) -> Point {
    pt(value.x, value.y)
}

fn add(a: Point, b: Vec2) -> Point {
    pt(a.x + b.x, a.y + b.y)
}

fn sub(a: Point, b: Point) -> Vec2 {
    vec2(a.x - b.x, a.y - b.y)
}

fn scale(value: Vec2, factor: f32) -> Vec2 {
    value * factor
}

fn center_of(area: Rect) -> Point {
    pt(area.x as f32 + area.width as f32 / 2.0, area.y as f32 + area.height as f32 / 2.0)
}

fn distance(a: Point, b: Point) -> f32 {
    let (x, y) = (f64::from(a.x - b.x), f64::from(a.y - b.y));
    (x * x + y * y).sqrt() as f32
}

fn safe_normalize(value: Vec2) -> Vec2 {
    if value == Vec2::ZERO {
        return Vec2::ZERO;
    }
    let length = distance(vec_point(value), pt(0.0, 0.0));
    value * (1.0 / length)
}

fn angle_between(from: Point, to: Point) -> f32 {
    (f64::from(to.y - from.y).atan2(f64::from(to.x - from.x)) + 0.0) as f32
}

fn wrap_angle(angle: f32) -> f32 {
    let sign = if angle > 0.0 { 1.0 } else if angle < 0.0 { -1.0 } else { 0.0 };
    ((angle * sign + std::f32::consts::PI) % std::f32::consts::TAU - std::f32::consts::PI) * sign
}

fn percent(value: f32, zero: f32, one: f32) -> f32 {
    ((value - zero) / (one - zero)).clamp(0.0, 1.0)
}

fn spinner_angle(rotation: f32) -> f32 {
    4.712_389 + (-std::f32::consts::FRAC_PI_2 - 4.712_389) * rotation
}

fn angle_vector(angle: f32, length: f32) -> Vec2 {
    let (sin, cos) = f64::from(angle).sin_cos();
    vec2(cos as f32 * length, sin as f32 * length)
}

fn sine_in_out(percent: f32) -> f32 {
    (-(f64::from(std::f32::consts::PI) * f64::from(percent)).cos() as f32) / 2.0 + 0.5
}

fn lerp_point(from: Point, to: Point, amount: f32) -> Point {
    pt(from.x + (to.x - from.x) * amount, from.y + (to.y - from.y) * amount)
}

fn approach(value: f32, target: f32, amount: f32) -> f32 {
    if value > target {
        (value - amount).max(target)
    } else {
        (value + amount).min(target)
    }
}

fn clamped_map(value: f32, min: f32, max: f32, new_min: f32, new_max: f32) -> f32 {
    ((value - min) / (max - min)).clamp(0.0, 1.0) * (new_max - new_min) + new_min
}

fn cube_out(percent: f32) -> f32 {
    1.0 - (1.0 - percent).powi(3)
}

// The port refreshes looping audio locally, independently of Scene.OnInterval.
fn refresh_lava_sound(time: f32) -> bool {
    ((time - DELTA) / 0.5).floor() < (time / 0.5).floor()
}

impl Random {
    fn unit(&mut self) -> f32 {
        self.next_f32()
    }
}


fn dust_graphic_draws(random: &mut Random, auto_control_eyes: bool) -> (f32, i32) {
    // Center choice, graphic offset, timer, eye angle and texture index.
    random.below(4);
    random.unit();
    random.unit();
    random.unit();
    random.below(128);
    if auto_control_eyes {
        random.unit();
        random.unit();
    }
    let seed = random.next();
    (0.0, seed)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::maps::{self, Value};
    use crate::player::Inventory;
    use crate::solids::TileMap;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn covert_loop_only_for_a_matching_save_prefix() {
        for name in ["FWAHAHA", "fwAhAHa!", "FWAHAHA🍓"] {
            assert!(loop_for_save(CRUSH_LOOP, name).ends_with("_covert"));
            assert_eq!(loop_for_save("return", name), "return");
        }
        for name in ["", "FWAHAH", " FWAHAHA", "FWAHAH🍓"] {
            assert_eq!(loop_for_save(CRUSH_LOOP, name), CRUSH_LOOP);
        }
    }

    #[derive(Default)]
    struct Writer {
        table: Vec<String>,
        body: Vec<u8>,
    }

    impl Writer {
        fn string(out: &mut Vec<u8>, text: &str) {
            out.push(text.len() as u8);
            out.extend(text.as_bytes());
        }

        fn name(&mut self, name: &str) {
            let index = self.table.iter().position(|entry| entry == name).unwrap_or_else(|| {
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
                        Self::string(&mut self.body, text);
                    }
                }
            }
            self.body.extend((children as i16).to_le_bytes());
        }
    }

    #[derive(Clone)]
    struct Placed {
        name: &'static str,
        attributes: Vec<(&'static str, Value)>,
        nodes: Vec<(i32, i32)>,
    }

    fn entity(name: &'static str, id: i32, x: f32, y: f32, width: i32, height: i32) -> Placed {
        Placed {
            name,
            attributes: vec![
                ("id", Value::Int(id)),
                ("x", Value::Int(x as i32)),
                ("y", Value::Int(y as i32)),
                ("width", Value::Int(width)),
                ("height", Value::Int(height)),
            ],
            nodes: Vec::new(),
        }
    }

    fn room(entities: Vec<Placed>) -> Room {
        static FILES: AtomicU32 = AtomicU32::new(0);
        let mut writer = Writer::default();
        writer.open("Map", &[], 1);
        writer.open("levels", &[], 1);
        writer.open("level", &[
            ("name", Value::Text("lvl_test".into())),
            ("x", Value::Int(0)),
            ("y", Value::Int(0)),
            ("width", Value::Int(320)),
            ("height", Value::Int(180)),
        ], 2);
        writer.open("entities", &[], entities.len());
        for entity in &entities {
            writer.open(entity.name, &entity.attributes, entity.nodes.len());
            for (x, y) in &entity.nodes {
                writer.open("node", &[("x", Value::Int(*x)), ("y", Value::Int(*y))], 0);
            }
        }
        writer.open("triggers", &[], 0);
        let mut bytes = Vec::new();
        Writer::string(&mut bytes, "CELESTE MAP");
        Writer::string(&mut bytes, "test");
        bytes.extend((writer.table.len() as i16).to_le_bytes());
        for name in &writer.table {
            Writer::string(&mut bytes, name);
        }
        bytes.extend(writer.body);
        let path = std::env::temp_dir().join(format!(
            "strawberry-hazards-{}-{}.bin",
            std::process::id(),
            FILES.fetch_add(1, Ordering::Relaxed),
        ));
        std::fs::write(&path, bytes).unwrap();
        let map = maps::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        map.rooms.into_iter().next().unwrap()
    }

    fn world() -> World {
        World::new(TileMap::default())
    }

    fn camera() -> View {
        View { position: pt(0.0, 0.0), size: (320.0, 180.0) }
    }

    fn player_at(x: i32, y: i32) -> Player {
        Player::new((x, y), Inventory::default())
    }

    #[test]
    fn static_spinner_kills_real_player_after_becoming_visible() {
        let mut world = world();
        let mut hazards = Hazards::load(
            &room(vec![entity("spinner", 1, 32.0, 32.0, 0, 0)]),
            1,
            CoreMode::Hot,
            &mut world,
            None,
            false,
            0,
        )
        .unwrap();
        let distant = player_at(300, 170);
        let distant = PlayerView::from(&distant);
        let mut effects = Vec::new();
        hazards.touch(&distant, &mut effects);
        assert!(!effects.iter().any(|effect| matches!(effect, Effect::Kill { .. })));
        hazards.update(&mut world, Some(&distant), camera(), &mut effects);
        assert!(!hazards.spinner_positions().next().unwrap().3);

        let player = player_at(32, 37);
        let view = PlayerView::from(&player);
        for _ in 0..4 {
            hazards.update(&mut world, Some(&view), camera(), &mut effects);
        }
        hazards.touch(&view, &mut effects);
        assert!(
            effects.iter().any(|effect| matches!(effect, Effect::Kill { hazard: HazardKind::Spinner, .. })),
            "player: {:?}, spinners: {:?}, effects: {:?}",
            view,
            hazards.spinner_positions().collect::<Vec<_>>(),
            effects,
        );
    }

    /// Crystals go on in a room change, so whoever comes in can die on one on the first
    /// tick after it. Without a change before, one has to wake first.
    #[test]
    fn crystals_are_awake_as_a_room_change_ends() {
        for ticks in [0, 39] {
            let mut world = world();
            let crystal = room(vec![entity("spinner", 1, 32.0, 32.0, 0, 0)]);
            let mut hazards =
                Hazards::load(&crystal, 1, CoreMode::Hot, &mut world, None, false, 0).unwrap();
            let player = player_at(32, 37);
            let view = PlayerView::from(&player);
            for tick in 1..=ticks {
                let clock = tick as f32 * DELTA;
                hazards.update_transition(&world, Some(&view), camera(), clock);
            }
            let mut effects = Vec::new();
            hazards.touch(&view, &mut effects);
            let mut kills = effects.iter();
            let kills = kills.any(|effect| matches!(effect, Effect::Kill { .. }));
            assert_eq!(kills, ticks > 0, "after {ticks} ticks of a room change");
        }
    }

    /// A room change moves no other hazard on, and not the clock that they all share. Dust
    /// can be touched from the start; were it to go on, it would find nobody near.
    #[test]
    fn only_crystals_go_on_in_a_room_change() {
        let mut world = world();
        // In the resort a spinner is dust.
        let dust = room(vec![entity("spinner", 1, 32.0, 32.0, 0, 0)]);
        let mut hazards =
            Hazards::load(&dust, 3, CoreMode::Hot, &mut world, None, false, 0).unwrap();
        let can_kill = |hazards: &Hazards| hazards.spinner_positions().all(|it| it.3);
        assert!(can_kill(&hazards));
        let time = hazards.time;
        for tick in 1..=39 {
            hazards.update_transition(&world, None, camera(), tick as f32 * DELTA);
        }
        assert!(can_kill(&hazards), "the dust has gone on");
        assert_eq!(hazards.time, time, "their own clock has gone on");
    }

    #[test]
    fn track_spinner_reaches_end_pauses_and_returns() {
        let mut track = entity("trackSpinner", 2, 0.0, 0.0, 0, 0);
        track.nodes.push((96, 0));
        let mut world = world();
        let mut hazards = Hazards::load(&room(vec![track]), 5, CoreMode::Hot, &mut world, None, false, 0).unwrap();
        let player = player_at(-1000, -1000);
        let view = PlayerView::from(&player);
        let mut effects = Vec::new();
        for _ in 0..12 {
            hazards.update(&mut world, Some(&view), camera(), &mut effects);
        }
        let middle = hazards.spinner_positions().next().unwrap().2;
        assert!(middle.x > 0.0 && middle.x < 96.0, "middle: {middle:?}");
        for _ in 0..12 {
            hazards.update(&mut world, Some(&view), camera(), &mut effects);
        }
        assert!((hazards.spinner_positions().next().unwrap().2.x - 96.0).abs() < 0.001);
        for _ in 0..12 {
            hazards.update(&mut world, Some(&view), camera(), &mut effects);
        }
        assert_eq!(hazards.spinner_positions().next().unwrap().2.x, 96.0);
        for _ in 0..24 {
            hazards.update(&mut world, Some(&view), camera(), &mut effects);
        }
        assert!(hazards.spinner_positions().next().unwrap().2.x < 96.0);
    }

    #[test]
    fn trigger_ledge_checks_sample_only_the_facing_or_side_span() {
        let mut hazards = Hazards::load(
            &room(vec![
                entity("triggerSpikesUp", 1, 32.0, 64.0, 48, 0),
                entity("triggerSpikesLeft", 2, 96.0, 32.0, 0, 48),
                entity("triggerSpikesDown", 3, 32.0, 96.0, 48, 0),
            ]),
            3,
            CoreMode::Hot,
            &mut world(),
            None,
            false,
            0,
        )
        .unwrap();
        for hazard in &mut hazards.hazards {
            let Hazard::Trigger(strip) = hazard else {
                unreachable!()
            };
            strip.spikes[4].extension = 1.0;
        }

        // Looking left samples 2..=4. Looking right samples 6..=8.
        let up = rect(48, 59, 8, 4);
        assert!(hazards.ledge_blocked(up, up.into(), Facing::Left));
        assert!(!hazards.ledge_blocked(up, up.into(), Facing::Right));
        let side = rect(88, 44, 8, 4);
        assert!(hazards.ledge_blocked(side, side.into(), Facing::Right));
        let higher = side.offset(0, -1);
        assert!(!hazards.ledge_blocked(higher, higher.into(), Facing::Right));
        let down = rect(48, 96, 8, 4);
        assert!(!hazards.ledge_blocked(down, down.into(), Facing::Left));
    }

    #[test]
    fn trigger_spikes_wait_for_player_to_leave() {
        let mut world = world();
        let mut hazards = Hazards::load(
            &room(vec![entity("triggerSpikesUp", 3, 32.0, 64.0, 16, 0)]),
            3,
            CoreMode::Hot,
            &mut world,
            None,
            false,
            0,
        )
        .unwrap();
        let player = player_at(36, 63);
        let view = PlayerView::from(&player);
        let mut effects = Vec::new();
        hazards.touch(&view, &mut effects);
        for _ in 0..60 {
            hazards.update(&mut world, Some(&view), camera(), &mut effects);
        }
        assert!(hazards.trigger_extensions(3).unwrap().iter().all(|spike| spike.extension == 0.0));
        assert!(hazards.trigger_extensions(3).unwrap().iter().any(|spike| spike.triggered));
        let away = player_at(300, 60);
        let away = PlayerView::from(&away);
        for _ in 0..32 {
            hazards.update(&mut world, Some(&away), camera(), &mut effects);
        }
        assert!(
            hazards.trigger_extensions(3).unwrap().iter().any(|spike| spike.extension > 0.0),
            "spikes: {:?}, effects: {:?}",
            hazards.trigger_extensions(3).unwrap(),
            effects,
        );
    }

    #[test]
    fn barriers_follow_core_mode() {
        let mut world = world();
        let entities = vec![
            entity("iceBlock", 4, 0.0, 0.0, 16, 16),
            entity("fireBarrier", 5, 32.0, 0.0, 16, 16),
        ];
        let mut hazards = Hazards::load(&room(entities), 9, CoreMode::Cold, &mut world, None, false, 0).unwrap();
        assert!(world.platform(hazards.platform_id(4).unwrap()).unwrap().collidable);
        assert!(!world.platform(hazards.platform_id(5).unwrap()).unwrap().collidable);
        let mut effects = Vec::new();
        hazards.set_core_mode(CoreMode::Hot, &mut world, &mut effects);
        assert!(!world.platform(hazards.platform_id(4).unwrap()).unwrap().collidable);
        assert!(world.platform(hazards.platform_id(5).unwrap()).unwrap().collidable);
    }

    #[test]
    fn lava_touches_by_its_fractional_edge() {
        // Above the map's origin, where a cast to i32 would lower the edge.
        let player = PlayerView::from(&player_at(100, -100));
        let feet = player.hurtbox.bottom() as f32;
        let head = player.hurtbox.y as f32;
        let load = |name| {
            let mut world = world();
            Hazards::load(&room(vec![entity(name, 7, 0.0, 0.0, 0, 0)]), 9, CoreMode::Hot, &mut world, None, false, 0).unwrap()
        };
        let kills = |hazards: &mut Hazards, at: f32| {
            for hazard in &mut hazards.hazards {
                match hazard {
                    Hazard::Rising(lava) => lava.y = at,
                    Hazard::Sandwich(lava) => lava.y = at,
                    _ => unreachable!(),
                }
            }
            let mut effects = Vec::new();
            hazards.touch(&player, &mut effects);
            effects.iter().any(|effect| matches!(effect, Effect::Kill { .. }))
        };
        for name in ["risingLava", "sandwichLava"] {
            let mut hazards = load(name);
            assert!(kills(&mut hazards, feet - 0.25), "{name}");
            assert!(!kills(&mut hazards, feet), "{name}");
        }
        // The sandwich's upper box ends 160 pixels above its lower one.
        let mut hazards = load("sandwichLava");
        assert!(kills(&mut hazards, head + 160.25));
        assert!(!kills(&mut hazards, head + 160.0));
    }

    /// Lava that comes along waits again, even behind the line where a new one starts at
    /// once. So it moves a tick later. One that was leaving stays behind.
    #[test]
    fn lava_that_comes_along_waits_again() {
        let player = player_at(100, 90);
        let view = PlayerView::from(&player);
        let load = |names: &[&'static str]| {
            let placed = names.iter().map(|name| entity(name, 7, 0.0, 0.0, 0, 0));
            let room = room(placed.collect());
            Hazards::load(&room, 9, CoreMode::Hot, &mut world(), Some(&view), false, 0).unwrap()
        };
        let cases = [
            (&["sandwichLava"][..], false, 2),
            (&["sandwichLava"], true, 1),
            (&["risingLava"], false, 1),
            (&[], false, 1),
        ];
        for (names, leaves, first) in cases {
            let mut before = load(names);
            if leaves {
                before.leave_sandwich_lava(7);
            }
            let mut hazards = load(&["sandwichLava"]);
            hazards.bring_sandwich_lava(&before);
            let (mut world, mut effects) = (world(), Vec::new());
            let start = hazards.lava_y(7);
            let moved = (1..=3).find(|_| {
                hazards.update(&mut world, Some(&view), camera(), &mut effects);
                hazards.lava_y(7) != start
            });
            assert_eq!(moved, Some(first), "{names:?}, leaving: {leaves}");
        }
    }

    #[test]
    fn rising_lava_keeps_to_the_floored_camera() {
        let mut world = world();
        let mut hazards =
            Hazards::load(&room(vec![entity("risingLava", 8, 0.0, 0.0, 0, 0)]), 9, CoreMode::Hot, &mut world, None, false, 0)
                .unwrap();
        let camera = View { position: pt(0.0, -200.25), size: (320.0, 180.0) };
        hazards.update(&mut world, None, camera, &mut Vec::new());
        // It is held 96 pixels below the centre line, then rises at double speed.
        assert_eq!(hazards.lava_y(8), Some(-201.0 + 180.0 - 12.0 + 96.0 - 60.0 * DELTA));
    }

    #[test]
    fn rising_crush_block_yields_before_counting_down() {
        let block = entity("crushBlock", 1, 96.0, 96.0, 32, 32);
        let mut world = world();
        let mut hazards = Hazards::load(&room(vec![block]), 6, CoreMode::Hot, &mut world, None, false, 0).unwrap();
        let id = hazards.platform_id(1).unwrap();
        let mut effects = Vec::new();
        assert!(hazards.dashed_into(id, (0, 1), &mut world, &mut effects));

        // The activation turn yields, then 24 updates consume the wait.
        for _ in 0..25 {
            hazards.update(&mut world, None, camera(), &mut effects);
        }
        assert!(!hazards.dashed_into(id, (1, 0), &mut world, &mut effects));
        for _ in 0..8 {
            hazards.update(&mut world, None, camera(), &mut effects);
        }
        let feet = Rect::new(89, 79, 8, 11);
        assert!(world.ground_below(feet, 1, true).is_none());
        hazards.update(&mut world, None, camera(), &mut effects);
        assert!(world.ground_below(feet, 1, true).is_some());
    }

    #[test]
    fn horizontal_crush_block_carries_at_the_current_attack_speed() {
        let block = entity("crushBlock", 1, 96.0, 96.0, 32, 32);
        let mut world = world();
        let mut hazards = Hazards::load(&room(vec![block]), 6, CoreMode::Hot, &mut world, None, false, 0).unwrap();
        let id = hazards.platform_id(1).unwrap();
        let mut effects = Vec::new();
        assert!(hazards.dashed_into(id, (1, 0), &mut world, &mut effects));
        for _ in 0..25 + 19 {
            effects.clear();
            hazards.update(&mut world, None, camera(), &mut effects);
        }
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::BlockMoved { from, to, lift_speed: (x, y), .. }
                if from.x == 72 && to.x == 70 && (*x + 19.0 * 500.0 * DELTA).abs() < 0.001 && *y == 0.0
        )));
    }

    #[test]
    fn crush_block_activates_only_on_allowed_axis() {
        let mut block = entity("crushBlock", 6, 32.0, 32.0, 32, 32);
        block.attributes.push(("axes", Value::Text("Horizontal".into())));
        let mut world = world();
        let mut hazards = Hazards::load(&room(vec![block]), 6, CoreMode::Hot, &mut world, None, false, 0).unwrap();
        let platform = hazards.platform_id(6).unwrap();
        let mut effects = Vec::new();
        assert!(!hazards.dashed_into(platform, (0, 1), &mut world, &mut effects));
        assert!(hazards.dashed_into(platform, (1, 0), &mut world, &mut effects));
        assert!(effects.iter().any(|effect| matches!(effect, Effect::DashRebound { .. })));
    }
}
