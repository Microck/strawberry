//! Runtime for one authored room, with explicit checkpoints and exit boundaries.

use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
};

use crate::{
    bridge::BridgeEvent,
    climb::{AttachedClimb, ClimbContact, ClimbMotion},
    crumble::CrumbleBlock,
    dash::{DashAim, DashTick, OrdinaryDash, VerticalAim},
    falling::FallingBlock,
    locomotion::{CollisionProbe, LocomotionTick, NormalLocomotion, NormalPosture},
    map::{Map, Node, Value},
    movement::{linux_140_horizontal_speed, Direction, PixelAxis, RunContext},
    refill::DashRefill,
    room_collision::{coord, BridgeSimulation, DashBlock, DreamRect, RoomCollision, SolidRect},
    spikes::SpikeField,
    spring::FloorSpring,
    story::{self, BridgeRescue, BridgeTutorialDash, Encounter, ScriptedWalk, WalkTarget},
    terrain::TerrainError,
    vertical::{JumpInput, NormalVertical},
    zip_mover::{ZipLift, ZipMotor, ZipTrack},
};

pub const REFERENCE_DT: f32 = 0.0166667;
const DEATH_RELOAD_TICKS: u8 = 67;
const SPIKE_RELOAD_TICKS: u8 = 95;
const RESPAWN_CONFIRM_TICKS: u8 = 33;
const RESPAWN_LOCK_TICKS: u8 = 35;
const OLD_SITE_WAKE_TICKS: u8 = 190;
const MIRROR_WALK_CUE: u16 = 87;
const MIRROR_RELEASE_AFTER_SETTLING: u16 = 835;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Bounds {
    pub fn contains(self, x: i32, y: i32) -> bool {
        (self.left..self.right).contains(&x) && (self.top..self.bottom).contains(&y)
    }

    fn runtime_bottom(self) -> Option<i32> {
        let height = i64::from(self.bottom) - i64::from(self.top);
        self.bottom.checked_sub(if height == 184 { 4 } else { 0 })
    }
}

/// Input sampled for a single fixed step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomInput {
    pub direction: Direction,
    pub jump_held: bool,
}

impl RoomInput {
    pub fn from_code(code: u8) -> Option<Self> {
        let direction = match code {
            b'0' | b'1' => Direction::Neutral,
            b'2' | b'3' => Direction::Right,
            b'4' | b'5' => Direction::Left,
            _ => return None,
        };
        Some(Self {
            direction,
            jump_held: code % 2 == 1,
        })
    }
}

/// One raw dash input sample. Releasing the button cancels an unspent buffer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DashInput {
    pub pressed: bool,
    pub held: bool,
}

/// Additional controls for the preview's stationary room climb.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GripInput {
    pub held: bool,
    pub motion: ClimbMotion,
}

impl GripInput {
    /// An extended replay code. Ordinary input codes leave grab released.
    pub fn replay(code: u8) -> Option<(RoomInput, Self)> {
        if let Some(input) = RoomInput::from_code(code) {
            return Some((input, Self::default()));
        }
        let (direction, motion) = match code {
            b'6' => (Direction::Right, ClimbMotion::Up),
            b'7' => (Direction::Right, ClimbMotion::Hold),
            b'8' => (Direction::Right, ClimbMotion::Down),
            b'U' => (Direction::Left, ClimbMotion::Up),
            b'H' => (Direction::Left, ClimbMotion::Hold),
            b'D' => (Direction::Left, ClimbMotion::Down),
            b'u' => (Direction::Neutral, ClimbMotion::Up),
            b'h' => (Direction::Neutral, ClimbMotion::Hold),
            b'd' => (Direction::Neutral, ClimbMotion::Down),
            _ => return None,
        };
        Some((
            RoomInput {
                direction,
                jump_held: false,
            },
            Self { held: true, motion },
        ))
    }
}

#[derive(Clone, Copy)]
struct GripState {
    current: Option<AttachedClimb>,
    stamina: f32,
    facing: i32,
    hop_wait: i32,
    forced_move: f32,
    forced_direction: Direction,
    wall_retention: Option<(f32, f32)>,
    crouched: bool,
    slide_remaining: f32,
    was_sliding: bool,
}

impl Default for GripState {
    fn default() -> Self {
        Self {
            current: None,
            stamina: 110.0,
            facing: 1,
            hop_wait: 0,
            forced_move: 0.0,
            forced_direction: Direction::Neutral,
            wall_retention: None,
            crouched: false,
            slide_remaining: 1.2,
            was_sliding: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SideExit {
    Left,
    Right,
    Up,
    Down,
}

/// A detected exit stops this runner; it does not load or animate another room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomTick {
    pub motion: LocomotionTick,
    pub left_bounds: bool,
    pub side_exit: Option<SideExit>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LifecycleEvent {
    Active,
    Died,
    Absent,
    Spawned,
    Recovering,
    ControlsReady,
}

/// The supported lead-in to Forsaken City's campfire dialogue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CityCampfirePhase {
    Exploring,
    Approach,
    Dialogue,
    Rest,
    SceneFinished,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CityCampfirePose {
    Duck,
    Sleep(u16),
}

#[derive(Clone, Copy, Debug)]
pub struct CityCampfireVisual {
    pub fire: [i32; 2],
    pub fire_age: Option<u16>,
    pub pose: Option<CityCampfirePose>,
    pub bird: Option<([f32; 2], u16)>,
}

#[derive(Clone, Copy)]
enum CityEndBeat {
    Exploring,
    Pending,
    Pause(u8),
    Walk(ScriptedWalk),
    Settle(u8),
    Turn(u8),
    Dialogue,
    RestLead(u8),
    WalkToFire(ScriptedWalk),
    LightFire(u8),
    WalkToRest(ScriptedWalk),
    WaitForBird(u16),
    FinalDialogue,
    EndPause(u8),
    SceneFinished,
}

#[derive(Clone, Copy)]
struct CityEnding {
    trigger: SolidRect,
    fire: [i32; 2],
    fire_age: Option<u16>,
    beat: CityEndBeat,
}

#[derive(Clone, Copy)]
enum MirrorBeat {
    Waiting,
    Approached,
    Cue(u8),
    Scene {
        age: u16,
        side: i32,
        settling: bool,
        end: Option<u16>,
    },
}

#[derive(Clone, Copy)]
struct DreamMirror {
    feet: [i32; 2],
    beat: MirrorBeat,
}

impl DreamMirror {
    fn observe(&mut self, x: i32, y: i32, height: i32) {
        let [mx, my] = self.feet.map(i64::from);
        let (x, y) = (i64::from(x), i64::from(y));
        let overlaps = |half| {
            x + 4 > mx - half && x - 4 < mx + half && y > my - 71 && y - i64::from(height) < my
        };
        self.beat = match self.beat {
            MirrorBeat::Waiting if overlaps(24) => MirrorBeat::Approached,
            MirrorBeat::Approached if !overlaps(40) => MirrorBeat::Cue(2),
            MirrorBeat::Cue(1) => MirrorBeat::Scene {
                age: 0,
                side: if x < mx { -1 } else { 1 },
                settling: false,
                end: None,
            },
            MirrorBeat::Cue(remaining) => MirrorBeat::Cue(remaining - 1),
            state => state,
        };
    }
}

#[derive(Clone, Copy)]
enum Recovery {
    Active,
    Absent {
        ticks: u8,
        spawn: [i32; 2],
        fell: bool,
    },
    Recovering(u8),
}

#[derive(Clone, Copy)]
struct FallCheckpoint {
    spawn: [i32; 2],
    maximum_top: i32,
}

impl FallCheckpoint {
    fn passed(self, feet: i32, height: i32) -> bool {
        i64::from(feet) - i64::from(height) > i64::from(self.maximum_top)
    }
}

#[derive(Clone, Copy)]
struct DashControl {
    active: Option<OrdinaryDash>,
    dream_flight: Option<f32>,
    dream_hitstop: u8,
    dream_crash: bool,
    dream_unlocked: bool,
    charged: bool,
    cooldown: f32,
    refill_delay: f32,
    floor_snap_updates: u8,
    button_buffer: f32,
}

impl DashControl {
    fn freezes_world_next(self) -> bool {
        self.dream_hitstop > 0 || self.active.is_some_and(|dash| dash.freezes_world_next())
    }
}

impl Default for DashControl {
    fn default() -> Self {
        Self {
            active: None,
            dream_flight: None,
            dream_hitstop: 0,
            dream_crash: false,
            dream_unlocked: false,
            charged: true,
            cooldown: 0.0,
            refill_delay: 0.0,
            floor_snap_updates: 0,
            button_buffer: 0.0,
        }
    }
}

#[derive(Clone, Copy)]
struct UpHandoff {
    target_y: i32,
    remaining: u8,
}

#[derive(Clone, Copy)]
struct DownHandoff {
    target_y: i32,
    remaining: u8,
}

#[derive(Clone, Copy)]
struct HorizontalHandoff {
    target_x: i32,
    target_y: i32,
    remaining: u8,
}

struct SpikeCheckpoint {
    spawn: [i32; 2],
    field: SpikeField,
    redirects: Vec<SpawnRedirect>,
}

struct SpawnRedirect {
    rect: SolidRect,
    spawn: [i32; 2],
    inside: bool,
}

pub struct RoomRun {
    pub name: String,
    pub bounds: Bounds,
    pub collision: RoomCollision,
    pub actor: NormalLocomotion,
    entry: [f32; 2],
    previous_jump_held: bool,
    jump_buffer: Option<f32>,
    bridge_simulation: Option<BridgeSimulation>,
    lifecycle_enabled: bool,
    fall_checkpoint: Option<FallCheckpoint>,
    spike_checkpoint: Option<SpikeCheckpoint>,
    recovery: Recovery,
    grip: GripState,
    encounter: Option<Encounter>,
    bridge_rescue: Option<BridgeRescue>,
    bridge_dash: Option<BridgeTutorialDash>,
    ordinary_dash: Option<DashControl>,
    broken_dash_blocks: BTreeMap<String, BTreeSet<i32>>,
    up_handoff: Option<UpHandoff>,
    down_handoff: Option<DownHandoff>,
    down_transition_disabled: bool,
    dream_mirror: Option<DreamMirror>,
    timed_side_handoffs: bool,
    horizontal_handoff: Option<HorizontalHandoff>,
    automatic_jump: bool,
    floor_springs: Option<Vec<FloorSpring>>,
    dash_refills: Option<Vec<DashRefill>>,
    refill_freeze: u8,
    zip_movers: Option<Vec<ZipMotor>>,
    falling_blocks: Option<Vec<FallingBlock>>,
    zip_lift: ZipLift,
    story_active: bool,
    story_walk: Option<ScriptedWalk>,
    story_next_move: u8,
    story_completed: bool,
    city_ending: Option<CityEnding>,
    old_site_wake: Option<u8>,
    neighbors: Vec<(String, Bounds)>,
    ended: bool,
}

fn move_zip_rider(
    axis: &mut PixelAxis,
    mut local: i32,
    delta: i32,
    mut blocked: impl FnMut(i32) -> bool,
) -> Option<i32> {
    let sign = delta.signum();
    let mut position = axis.position();
    for _ in 0..delta.unsigned_abs() {
        let next = local.checked_add(sign)?;
        if blocked(next) {
            break;
        }
        position = position.checked_add(sign)?;
        local = next;
    }
    *axis = PixelAxis::from_snapshot(position, axis.remainder())?;
    Some(local)
}

fn room_name<'n>(room: &'n Node<'_>) -> Result<&'n str, TerrainError> {
    match room.attributes.iter().find(|(k, _)| *k == "name") {
        Some((_, Value::Text(name))) if !name.is_empty() => Ok(name),
        _ => Err(TerrainError("invalid room name")),
    }
}

fn room_bounds(room: &Node<'_>) -> Result<Bounds, TerrainError> {
    let left = coord(room, "x").ok_or(TerrainError("invalid room X"))?;
    let top = coord(room, "y").ok_or(TerrainError("invalid room Y"))?;
    let right = coord(room, "width")
        .filter(|&v| v > 0)
        .and_then(|v| left.checked_add(v))
        .ok_or(TerrainError("invalid room right edge"))?;
    let bottom = coord(room, "height")
        .filter(|&v| v > 0)
        .and_then(|v| top.checked_add(v))
        .ok_or(TerrainError("invalid room bottom edge"))?;
    Ok(Bounds {
        left,
        top,
        right,
        bottom,
    })
}

fn authored_spawns(room: &Node<'_>, bounds: Bounds) -> Option<Vec<[i32; 2]>> {
    room.children
        .iter()
        .filter(|n| n.name == "entities")
        .flat_map(|n| &n.children)
        .filter(|n| n.name == "player")
        .map(|spawn| {
            let x = bounds.left.checked_add(coord(spawn, "x")?)?;
            let y = bounds.top.checked_add(coord(spawn, "y")?)?;
            bounds.contains(x, y).then_some([x, y])
        })
        .collect()
}

fn authored_spawn(room: &Node<'_>, bounds: Bounds) -> Option<[i32; 2]> {
    match authored_spawns(room, bounds)?.as_slice() {
        [one] => Some(*one),
        _ => None,
    }
}

fn nearest_spawn(room: &Node<'_>, bounds: Bounds, entry: [f32; 2]) -> Option<[i32; 2]> {
    let squared_distance = |point: [i32; 2]| {
        let dx = point[0] as f32 - entry[0];
        let dy = point[1] as f32 - entry[1];
        dx * dx + dy * dy
    };
    authored_spawns(room, bounds)?
        .into_iter()
        .min_by(|&a, &b| squared_distance(a).total_cmp(&squared_distance(b)))
}

impl RoomRun {
    /// Resolve a particular zero-based authored spawn in map order.
    pub fn spawn_at(map: &Map<'_>, name: &str, index: usize) -> Result<[i32; 2], TerrainError> {
        let room = Self::find_room(map, name)?;
        authored_spawns(room, room_bounds(room)?)
            .and_then(|spawns| spawns.get(index).copied())
            .ok_or(TerrainError("missing or invalid indexed room spawn"))
    }

    fn find_room<'m, 'a>(map: &'m Map<'a>, name: &str) -> Result<&'m Node<'a>, TerrainError> {
        let mut rooms = map
            .root
            .children
            .iter()
            .filter(|n| n.name == "levels")
            .flat_map(|n| &n.children)
            .filter(|n| n.name == "level" && room_name(n) == Ok(name));
        let room = rooms.next().ok_or(TerrainError("room not found"))?;
        if rooms.next().is_some() {
            return Err(TerrainError("ambiguous room name"));
        }
        Ok(room)
    }

    /// Resolve a room's only authored player spawn in world coordinates.
    /// A room with multiple, missing, or invalid spawns needs an explicit start.
    pub fn single_spawn(map: &Map<'_>, name: &str) -> Result<[i32; 2], TerrainError> {
        let room = Self::find_room(map, name)?;
        authored_spawn(room, room_bounds(room)?)
            .ok_or(TerrainError("room needs one valid player spawn"))
    }

    pub fn load(map: &Map<'_>, name: &str, actor: NormalLocomotion) -> Result<Self, TerrainError> {
        let levels = map
            .root
            .children
            .iter()
            .filter(|n| n.name == "levels")
            .flat_map(|n| n.children.iter())
            .filter(|n| n.name == "level");
        let mut matches = levels.clone().filter(|n| room_name(n) == Ok(name));
        let room = matches.next().ok_or(TerrainError("room not found"))?;
        if matches.next().is_some() {
            return Err(TerrainError("ambiguous room name"));
        }
        let bounds = room_bounds(room)?;
        let neighbors = levels
            .filter(|n| !std::ptr::eq(*n, room))
            .map(|n| Ok((room_name(n)?.to_owned(), room_bounds(n)?)))
            .collect::<Result<_, TerrainError>>()?;
        if !bounds.contains(actor.horizontal.position(), actor.vertical.axis.position()) {
            return Err(TerrainError("checkpoint is outside room"));
        }
        let collision = RoomCollision::from_room(room)?;
        Ok(Self {
            name: name.to_owned(),
            bounds,
            collision,
            actor,
            entry: [
                actor.horizontal.position() as f32 + actor.horizontal.remainder(),
                actor.vertical.axis.position() as f32 + actor.vertical.axis.remainder(),
            ],
            previous_jump_held: false,
            jump_buffer: None,
            bridge_simulation: None,
            lifecycle_enabled: false,
            fall_checkpoint: None,
            spike_checkpoint: None,
            recovery: Recovery::Active,
            grip: GripState::default(),
            encounter: Encounter::load(room, bounds.left, bounds.top),
            bridge_rescue: BridgeRescue::load(room, bounds.left, bounds.top),
            bridge_dash: None,
            ordinary_dash: None,
            broken_dash_blocks: BTreeMap::new(),
            up_handoff: None,
            down_handoff: None,
            dream_mirror: None,
            down_transition_disabled: room.attributes.iter().any(|(key, value)| {
                *key == "disableDownTransition" && matches!(value, Value::Bool(true))
            }),
            timed_side_handoffs: false,
            horizontal_handoff: None,
            automatic_jump: false,
            floor_springs: None,
            dash_refills: None,
            refill_freeze: 0,
            zip_movers: None,
            falling_blocks: None,
            zip_lift: ZipLift::default(),
            story_active: false,
            story_walk: None,
            story_next_move: 0,
            story_completed: false,
            city_ending: None,
            old_site_wake: None,
            neighbors,
            ended: false,
        })
    }

    /// Drive one normal-state frame and report when the actor leaves the
    /// loaded room's bounds. Does not advance further after an exit.
    pub fn step(&mut self, input: RoomInput) -> Option<RoomTick> {
        self.step_with_grip(input, GripInput::default())
    }

    pub fn attached(&self) -> bool {
        self.grip.current.is_some()
    }

    pub fn stamina(&self) -> f32 {
        self.grip.stamina
    }

    pub fn collider_height(&self) -> i32 {
        if self.grip.crouched {
            6
        } else {
            11
        }
    }

    pub fn story_locked(&self) -> bool {
        self.story_active
    }

    /// Whether a delivered movement cue still owns the player.
    pub fn story_walking(&self) -> bool {
        self.story_walk.is_some()
    }

    /// Deliver the next movement cue while the scene is active.
    /// Cue timing and dialogue rendering are outside this method.
    pub fn story_walk_cue(&mut self, cue: u8) -> bool {
        if !self.story_locked() || cue != self.story_next_move || self.story_walk.is_some() {
            return false;
        }
        let Some(encounter) = self.encounter else {
            return false;
        };
        let target = match cue {
            0 => encounter.x.checked_sub(20).map(WalkTarget::Near),
            1 => encounter.x.checked_add(48).map(WalkTarget::Exact),
            _ => None,
        };
        let Some(target) = target else {
            return false;
        };
        self.story_walk = Some(ScriptedWalk::new(target, self.actor.horizontal.position()));
        self.story_next_move += 1;
        true
    }

    /// Deliver the final cutscene marker after its two movement cues.
    pub fn story_finish(&mut self) -> bool {
        if !self.story_locked() || self.story_next_move != 2 || self.story_walk.is_some() {
            return false;
        }
        let Some(end) = self
            .encounter
            .and_then(|encounter| encounter.x.checked_add(48))
        else {
            return false;
        };
        let Some(axis) = PixelAxis::from_snapshot(end, self.actor.horizontal.remainder()) else {
            return false;
        };
        if !self
            .bounds
            .contains(end, self.actor.vertical.axis.position())
        {
            return false;
        }
        self.actor.horizontal = axis;
        self.grip.facing = -1;
        self.story_active = false;
        self.story_completed = true;
        self.encounter = None;
        true
    }

    /// Drive the first authored scene's entry and scripted settling.
    /// Cues must be supplied by the caller; this method does not render dialogue.
    pub fn step_with_story(&mut self, input: RoomInput, grip: GripInput) -> Option<RoomTick> {
        if self.ended || !self.in_bounds() {
            return None;
        }
        if self.story_completed || !self.encounter.is_some_and(Encounter::locked) {
            let tick = self.step_with_grip(input, grip)?;
            let x = self.actor.horizontal.position();
            let y = self.actor.vertical.axis.position();
            if let Some(encounter) = self.encounter.as_mut().filter(|_| !self.story_completed) {
                let on_ground = x
                    .checked_sub(self.bounds.left)
                    .zip(
                        y.checked_sub(self.bounds.top)
                            .and_then(|v| v.checked_add(1)),
                    )
                    .is_some_and(|(x, y)| {
                        self.collision.blocks_posture(
                            CollisionProbe::Ground,
                            x,
                            y,
                            self.grip.crouched,
                        )
                    });
                encounter.sample(x, y, self.grip.facing, on_ground);
            }
            return Some(tick);
        }
        let (x, y) = (
            self.actor.horizontal.position(),
            self.actor.vertical.axis.position(),
        );
        let block_at = |probe, x: i32, y: i32, crouched| {
            let (Some(x), Some(y)) = (
                x.checked_sub(self.bounds.left),
                y.checked_sub(self.bounds.top),
            ) else {
                return true;
            };
            self.collision.blocks_posture(probe, x, y, crouched)
        };
        let grounded = self
            .actor
            .vertical
            .is_grounded(|y| block_at(CollisionProbe::Ground, x, y, self.grip.crouched))?;
        let mut actor = self.actor;
        let remains_crouched =
            self.grip.crouched && block_at(CollisionProbe::Horizontal, x, y, false);
        let block = |probe, x, y| block_at(probe, x, y, remains_crouched);
        let moving = self.story_walk.is_some_and(|walk| {
            walk.drive(&mut actor, REFERENCE_DT, |x| {
                block(CollisionProbe::Horizontal, x, y)
            })
        });
        story::settle(&mut actor, grounded, moving, REFERENCE_DT);
        let (blocked_x, blocked_y) = actor.integrate_velocity(REFERENCE_DT, block)?;
        self.actor = actor;
        self.story_active = true;
        if !moving {
            self.story_walk = None;
        }
        self.previous_jump_held = input.jump_held;
        self.grip.current = None;
        self.grip.crouched = remains_crouched;
        self.ended = !self.in_bounds();
        if grounded {
            self.grip.stamina = 110.0;
        }
        Some(RoomTick {
            motion: LocomotionTick {
                before_move_grounded: grounded,
                jumped: false,
                blocked_x,
                blocked_y,
            },
            left_bounds: self.ended,
            side_exit: None,
        })
    }

    /// Opt in to the original held jump buffer for supported normal movement.
    /// Older reference captures inject press edges after the native buffer.
    pub fn enable_buffered_jump(&mut self) {
        self.jump_buffer = Some(0.0);
    }

    /// Opt in to dynamic bridge collision in this room and later handoffs.
    pub fn enable_bridge_collapse(&mut self) -> Result<(), TerrainError> {
        if self.bridge_simulation.is_none() {
            self.bridge_simulation = Some(self.collision.bridge_simulation()?);
        }
        Ok(())
    }

    /// Opt in to the measured fall-and-respawn sequence for a bridge room with
    /// one in-bounds authored spawn, no respawn redirect or lower neighbor.
    pub fn enable_fall_lifecycle(&mut self, map: &Map<'_>) {
        self.lifecycle_enabled = true;
        self.fall_checkpoint = None;
        if !self.collision.has_bridge() {
            return;
        }
        let Some(level) = map
            .root
            .children
            .iter()
            .filter(|n| n.name == "levels")
            .flat_map(|n| &n.children)
            .find(|n| room_name(n) == Ok(self.name.as_str()))
        else {
            return;
        };
        let Some(runtime_bottom) = self.bounds.runtime_bottom() else {
            return;
        };
        let Some(maximum_top) = runtime_bottom.checked_add(4) else {
            return;
        };
        if self.neighbors.iter().any(|(_, b)| {
            b.left < self.bounds.right
                && self.bounds.left < b.right
                && b.top >= runtime_bottom
                && i64::from(b.top) - i64::from(runtime_bottom) <= 16
        }) {
            return;
        }
        if level
            .children
            .iter()
            .filter(|n| n.name == "triggers")
            .flat_map(|n| &n.children)
            .any(|n| n.name == "respawnTargetTrigger" || n.name == "changeRespawnTrigger")
        {
            return;
        }
        if let Some(spawn) = authored_spawn(level, self.bounds) {
            self.fall_checkpoint = Some(FallCheckpoint { spawn, maximum_top });
        }
    }

    /// Choose the initial authored spike checkpoint and load supported redirects.
    /// No-node changes and explicit respawn-target triggers are not simulated.
    pub fn enable_spike_respawn(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        const BAD: TerrainError = TerrainError("invalid checkpoint redirect rectangle or target");
        self.spike_checkpoint = None;
        let level = map
            .root
            .children
            .iter()
            .filter(|n| n.name == "levels")
            .flat_map(|n| &n.children)
            .find(|n| room_name(n) == Ok(self.name.as_str()))
            .ok_or(TerrainError("missing spike room"))?;
        let Some(spawn) = nearest_spawn(level, self.bounds, self.entry) else {
            return Ok(());
        };
        let mut redirects = Vec::new();
        for n in level
            .children
            .iter()
            .filter(|n| n.name == "triggers")
            .flat_map(|n| &n.children)
        {
            if n.name == "respawnTargetTrigger" {
                return Ok(());
            }
            if n.name != "changeRespawnTrigger" {
                continue;
            }
            let mut targets = n.children.iter().filter(|n| n.name == "node");
            let Some(target) = targets.next() else {
                return Ok(());
            };
            if targets.next().is_some() {
                return Ok(());
            }
            let world = |element, name, origin| {
                coord(element, name)
                    .and_then(|offset| i32::checked_add(origin, offset))
                    .ok_or(BAD)
            };
            let left = world(n, "x", self.bounds.left)?;
            let top = world(n, "y", self.bounds.top)?;
            let extent = |key, start| {
                coord(n, key)
                    .filter(|&size| size > 0)
                    .and_then(|size| i32::checked_add(start, size))
                    .ok_or(BAD)
            };
            let target = [
                world(target, "x", self.bounds.left)? as f32,
                world(target, "y", self.bounds.top)? as f32,
            ];
            redirects.push(SpawnRedirect {
                rect: SolidRect {
                    left,
                    top,
                    right: extent("width", left)?,
                    bottom: extent("height", top)?,
                },
                spawn: nearest_spawn(level, self.bounds, target).ok_or(BAD)?,
                inside: false,
            });
        }
        let mut field = SpikeField::from_room(level)?;
        field.attach_to_falling(
            &self.collision.falling_solids,
            [self.bounds.left, self.bounds.top],
        );
        self.spike_checkpoint = Some(SpikeCheckpoint {
            spawn,
            field,
            redirects,
        });
        Ok(())
    }

    fn update_spike_checkpoint(&mut self) {
        let height = self.collider_height();
        let Some(point) = &mut self.spike_checkpoint else {
            return;
        };
        let x = self.actor.horizontal.position();
        let y = self.actor.vertical.axis.position();
        let (Some(left), Some(top), Some(right)) =
            (x.checked_sub(4), y.checked_sub(height), x.checked_add(4))
        else {
            return;
        };
        for redirect in &mut point.redirects {
            let inside = redirect.rect.overlaps(left, top, right, y);
            if inside && !redirect.inside {
                point.spawn = redirect.spawn;
            }
            redirect.inside = inside;
        }
    }

    pub fn spike_respawn_point(&self) -> Option<[i32; 2]> {
        self.spike_checkpoint.as_ref().map(|p| p.spawn)
    }

    pub fn enable_dash_refills(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        let level = map
            .root
            .children
            .iter()
            .filter(|n| n.name == "levels")
            .flat_map(|n| &n.children)
            .find(|n| room_name(n) == Ok(self.name.as_str()))
            .ok_or(TerrainError("missing dash refill room"))?;
        self.dash_refills = Some(DashRefill::load_pickups(level)?);
        Ok(())
    }

    pub fn dash_refill_markers(&self) -> impl Iterator<Item = [i64; 4]> + '_ {
        self.dash_refills
            .iter()
            .flatten()
            .filter_map(|p| p.marker())
    }

    fn advance_dash_refills(&mut self) {
        let (Some(control), Some(pickups)) = (&mut self.ordinary_dash, &mut self.dash_refills)
        else {
            return;
        };
        for pickup in pickups {
            if !control.charged && pickup.touch(self.actor, self.grip.crouched) {
                pickup.take();
                control.charged = true;
                self.grip.stamina = 110.0;
                // A pickup on the dash-press frame shares that dash's freeze.
                // A later pickup stops the world for three raw updates on its own.
                if !control.freezes_world_next() {
                    self.refill_freeze = 3;
                }
            }
            pickup.advance();
        }
    }

    pub fn enable_floor_springs(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        let level = map
            .root
            .children
            .iter()
            .filter(|n| n.name == "levels")
            .flat_map(|n| &n.children)
            .find(|n| room_name(n) == Ok(self.name.as_str()))
            .ok_or(TerrainError("missing spring room"))?;
        self.floor_springs = Some(FloorSpring::from_room(level)?);
        Ok(())
    }

    pub fn enable_zip_movers(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        let level = map
            .root
            .children
            .iter()
            .filter(|n| n.name == "levels")
            .flat_map(|n| &n.children)
            .find(|n| room_name(n) == Ok(self.name.as_str()))
            .ok_or(TerrainError("missing zip mover room"))?;
        let motors: Vec<_> = ZipTrack::from_room(level)?
            .into_iter()
            .map(ZipMotor::new)
            .collect();
        self.collision.zip_solids = motors.iter().map(|m| Some(m.solid())).collect();
        self.zip_movers = Some(motors);
        self.zip_lift = ZipLift::default();
        Ok(())
    }

    /// Before dream dash is unlocked, authored dream blocks are solid at their origins.
    pub fn enable_dormant_dream_blocks(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        const BAD: TerrainError = TerrainError("invalid dormant dream block geometry");
        if self.collision.dormant_dreams.is_some() {
            return Ok(());
        }
        let room = Self::find_room(map, &self.name)?;
        let blocks = room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|n| &n.children)
            .filter(|n| n.name == "dreamBlock")
            .map(|n| {
                let left = coord(n, "x").ok_or(BAD)?;
                let top = coord(n, "y").ok_or(BAD)?;
                let extent = |key| {
                    coord(n, key)
                        .filter(|&v| (1..=16_384).contains(&v))
                        .ok_or(BAD)
                };
                let right = left.checked_add(extent("width")?).ok_or(BAD)?;
                let bottom = top.checked_add(extent("height")?).ok_or(BAD)?;
                Ok(DreamRect {
                    body: SolidRect {
                        left,
                        top,
                        right,
                        bottom,
                    },
                    has_path: n.children.iter().any(|n| n.name == "node"),
                })
            })
            .collect::<Result<Vec<_>, TerrainError>>()?;
        let mirror = room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|n| &n.children)
            .filter(|n| n.name == "dreammirror")
            .map(|n| {
                let x = self
                    .bounds
                    .left
                    .checked_add(coord(n, "x")?)
                    .filter(|x| x.checked_add(8).is_some() && x.checked_sub(8).is_some())?;
                let y = self.bounds.top.checked_add(coord(n, "y")?)?;
                Some(DreamMirror {
                    feet: [x, y],
                    beat: MirrorBeat::Waiting,
                })
            })
            .collect::<Option<Vec<_>>>()
            .filter(|mirrors| mirrors.len() <= 1)
            .ok_or(TerrainError("invalid dream mirror geometry"))?;
        self.dream_mirror = mirror.first().copied();
        self.collision.dormant_dreams = Some(blocks);
        Ok(())
    }

    /// Unlock travel through stationary authored dream blocks. Old Site
    /// starts with this disabled; a direct room probe can explicitly unlock it.
    pub fn enable_dream_dash(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        if self.ordinary_dash.is_none() {
            return Err(TerrainError("dream dash requires ordinary dash"));
        }
        self.enable_dormant_dream_blocks(map)?;
        if let Some(control) = &mut self.ordinary_dash {
            control.dream_unlocked = true;
        }
        Ok(())
    }

    pub fn dream_blocks_enabled(&self) -> bool {
        self.collision.dormant_dreams.is_some()
    }

    pub fn dream_dash_unlocked(&self) -> bool {
        self.ordinary_dash.is_some_and(|c| c.dream_unlocked)
    }

    pub fn dream_mirror_visual(&self) -> Option<([i32; 2], bool)> {
        self.dream_mirror
            .map(|mirror| (mirror.feet, self.dream_dash_unlocked()))
    }

    pub fn dream_mirror_cinematic(&self) -> bool {
        !self.dream_dash_unlocked()
            && self
                .dream_mirror
                .is_some_and(|mirror| matches!(mirror.beat, MirrorBeat::Scene { .. }))
    }

    pub fn is_dream_dashing(&self) -> bool {
        self.ordinary_dash.is_some_and(|c| c.dream_flight.is_some())
    }

    pub fn dormant_dream_rectangles(&self) -> impl Iterator<Item = [i64; 4]> + '_ {
        let x = i64::from(self.bounds.left);
        let y = i64::from(self.bounds.top);
        self.collision
            .dormant_dreams
            .iter()
            .flatten()
            .map(move |d| {
                let r = d.body;
                [
                    x + i64::from(r.left),
                    y + i64::from(r.top),
                    x + i64::from(r.right),
                    y + i64::from(r.bottom),
                ]
            })
    }

    /// Enable ordinary top-triggered falling blocks and their authored strips.
    pub fn enable_falling_blocks(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        if self.falling_blocks.is_some() {
            return Ok(());
        }
        let room = map
            .root
            .children
            .iter()
            .filter(|n| n.name == "levels")
            .flat_map(|n| &n.children)
            .find(|n| room_name(n) == Ok(&self.name))
            .ok_or(TerrainError("missing falling-block room"))?;
        let blocks = FallingBlock::from_room(room)?;
        self.collision.falling_solids = blocks.iter().map(|b| b.solid()).collect();
        if let Some(checkpoint) = &mut self.spike_checkpoint {
            checkpoint.field.attach_to_falling(
                &self.collision.falling_solids,
                [self.bounds.left, self.bounds.top],
            );
        }
        self.falling_blocks = Some(blocks);
        Ok(())
    }

    pub fn falling_rectangles(&self) -> impl Iterator<Item = ([i64; 4], bool)> + '_ {
        let x = i64::from(self.bounds.left);
        let y = i64::from(self.bounds.top);
        self.falling_blocks.iter().flatten().filter_map(move |b| {
            let r = b.solid()?;
            Some((
                [
                    x + i64::from(r.left),
                    y + i64::from(r.top),
                    x + i64::from(r.right),
                    y + i64::from(r.bottom),
                ],
                b.warning(),
            ))
        })
    }

    pub fn enable_crumble_blocks(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        let level = map
            .root
            .children
            .iter()
            .filter(|n| n.name == "levels")
            .flat_map(|n| &n.children)
            .find(|n| room_name(n) == Ok(self.name.as_str()))
            .ok_or(TerrainError("missing crumble room"))?;
        self.collision.crumbles = Some(CrumbleBlock::from_room(level)?);
        Ok(())
    }

    /// Keep authored dash blocks scoped to the City movement preview.
    pub fn enable_dash_blocks(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        let level = map
            .root
            .children
            .iter()
            .filter(|n| n.name == "levels")
            .flat_map(|n| &n.children)
            .find(|n| room_name(n) == Ok(self.name.as_str()))
            .ok_or(TerrainError("missing dash block room"))?;
        let already_broken = self.broken_dash_blocks.get(&self.name);
        let mut blocks = DashBlock::read_room_blocks(level)?;
        if let Some(broken) = already_broken {
            for block in &mut blocks {
                block.intact = !block.persistent_id.is_some_and(|id| broken.contains(&id));
            }
        }
        self.collision.dash_blocks = Some(blocks);
        Ok(())
    }

    fn restore_dash_blocks_from(
        &mut self,
        previous: &Self,
        map: &Map<'_>,
    ) -> Result<(), TerrainError> {
        if previous.collision.dash_blocks.is_some() {
            self.broken_dash_blocks
                .clone_from(&previous.broken_dash_blocks);
            self.enable_dash_blocks(map)?;
        }
        Ok(())
    }

    pub fn dash_block_rectangles(&self) -> impl Iterator<Item = [i64; 4]> + '_ {
        let x = i64::from(self.bounds.left);
        let y = i64::from(self.bounds.top);
        self.collision
            .dash_blocks
            .iter()
            .flatten()
            .filter(|b| b.intact)
            .map(move |b| {
                let r = b.rect;
                [
                    x + i64::from(r.left),
                    y + i64::from(r.top),
                    x + i64::from(r.right),
                    y + i64::from(r.bottom),
                ]
            })
    }

    pub fn crumble_rectangles(&self) -> impl Iterator<Item = ([i64; 4], bool)> + '_ {
        let x = i64::from(self.bounds.left);
        let y = i64::from(self.bounds.top);
        self.collision
            .crumbles
            .iter()
            .flatten()
            .filter(|b| b.solid())
            .map(move |b| {
                let r = b.rect;
                (
                    [
                        x + i64::from(r.left),
                        y + i64::from(r.top),
                        x + i64::from(r.right),
                        y + i64::from(r.bottom),
                    ],
                    b.warning(),
                )
            })
    }

    pub fn zip_rectangles(&self) -> impl Iterator<Item = [i64; 4]> + '_ {
        let x = i64::from(self.bounds.left);
        let y = i64::from(self.bounds.top);
        self.collision.zip_solids.iter().flatten().map(move |r| {
            [
                x + i64::from(r.left),
                y + i64::from(r.top),
                x + i64::from(r.right),
                y + i64::from(r.bottom),
            ]
        })
    }

    pub fn spring_rectangles(&self) -> impl Iterator<Item = [i64; 4]> + '_ {
        self.floor_springs
            .iter()
            .flatten()
            .map(|spring| spring.rectangle())
    }

    pub fn spike_rectangles(&self) -> impl Iterator<Item = [i64; 4]> + '_ {
        self.spike_checkpoint
            .iter()
            .flat_map(|p| p.field.rectangles())
    }

    pub fn step_with_dash_lifecycle(
        &mut self,
        map: &Map<'_>,
        input: RoomInput,
        grip: GripInput,
        dash_pressed: bool,
    ) -> Result<(RoomTick, LifecycleEvent), TerrainError> {
        self.advance_lifecycle(map, input, grip, |runner, input, grip| {
            runner.step_with_dash(input, grip, dash_pressed)
        })
    }

    pub fn step_with_buffered_dash_lifecycle(
        &mut self,
        map: &Map<'_>,
        input: RoomInput,
        grip: GripInput,
        dash: DashInput,
    ) -> Result<(RoomTick, LifecycleEvent), TerrainError> {
        self.advance_lifecycle(map, input, grip, |runner, input, grip| {
            runner.step_dash_button(input, grip, dash.pressed, Some(dash.held))
        })
    }

    pub fn enable_old_site_wake(&mut self) {
        if self.name == "lvl_start" {
            self.old_site_wake = Some(0);
        }
    }

    /// The local wake-up sprite frame, or None once the player has control.
    pub fn old_site_wake_frame(&self) -> Option<usize> {
        let age = usize::from(self.old_site_wake?);
        let seq = age.saturating_sub(31) / 6;
        Some(match seq {
            0..=4 => seq,
            5..=14 => 5,
            _ => (seq - 9).min(14),
        })
    }

    /// Read the authored campfire trigger and bonfire position in the City end room.
    pub fn enable_city_ending(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        const BAD: TerrainError = TerrainError("invalid City campfire geometry");
        if self.name != "lvl_end" || self.ordinary_dash.is_none() {
            return Ok(());
        }
        let Some(room) = map
            .root
            .children
            .iter()
            .filter(|n| n.name == "levels")
            .flat_map(|n| &n.children)
            .find(|n| room_name(n) == Ok(&self.name))
        else {
            return Ok(());
        };
        let mut triggers = room
            .children
            .iter()
            .filter(|n| n.name == "triggers")
            .flat_map(|n| &n.children)
            .filter(|n| {
                n.name == "eventTrigger"
                    && n.attributes.iter().any(|(key, value)| {
                        *key == "event" && matches!(value, Value::Text(tag) if tag == "end_city")
                    })
            });
        let Some(trigger) = triggers.next() else {
            return Ok(());
        };
        let mut fires = room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|n| &n.children)
            .filter(|n| n.name == "bonfire");
        let fire = fires.next().ok_or(BAD)?;
        if triggers.next().is_some() || fires.next().is_some() {
            return Err(BAD);
        }
        let left = self
            .bounds
            .left
            .checked_add(coord(trigger, "x").ok_or(BAD)?)
            .ok_or(BAD)?;
        let top = self
            .bounds
            .top
            .checked_add(coord(trigger, "y").ok_or(BAD)?)
            .ok_or(BAD)?;
        let size = |key| coord(trigger, key).filter(|&v| v > 0).ok_or(BAD);
        let right = left.checked_add(size("width")?).ok_or(BAD)?;
        let bottom = top.checked_add(size("height")?).ok_or(BAD)?;
        let fire = [
            self.bounds
                .left
                .checked_add(coord(fire, "x").ok_or(BAD)?)
                .ok_or(BAD)?,
            self.bounds
                .top
                .checked_add(coord(fire, "y").ok_or(BAD)?)
                .ok_or(BAD)?,
        ];
        let destination = fire[0].checked_add(40).ok_or(BAD)?;
        if self.bounds.left > left
            || self.bounds.right < right
            || self.bounds.top > top
            || self.bounds.bottom < bottom
            || !(self.bounds.left..self.bounds.right).contains(&destination)
        {
            return Err(BAD);
        }
        self.city_ending = Some(CityEnding {
            trigger: SolidRect {
                left,
                top,
                right,
                bottom,
            },
            fire,
            fire_age: None,
            beat: CityEndBeat::Exploring,
        });
        Ok(())
    }

    pub fn city_campfire_phase(&self) -> CityCampfirePhase {
        match self.city_ending.map(|e| e.beat) {
            None | Some(CityEndBeat::Exploring | CityEndBeat::Pending) => {
                CityCampfirePhase::Exploring
            }
            Some(CityEndBeat::Dialogue | CityEndBeat::FinalDialogue) => CityCampfirePhase::Dialogue,
            Some(
                CityEndBeat::RestLead(_)
                | CityEndBeat::WalkToFire(_)
                | CityEndBeat::LightFire(_)
                | CityEndBeat::WalkToRest(_)
                | CityEndBeat::WaitForBird(_)
                | CityEndBeat::EndPause(_),
            ) => CityCampfirePhase::Rest,
            Some(CityEndBeat::SceneFinished) => CityCampfirePhase::SceneFinished,
            _ => CityCampfirePhase::Approach,
        }
    }

    /// The authored dialogue calls this once, after its first page closes.
    pub fn city_campfire_rest_cue(&mut self) -> bool {
        if let Some(ending) = &mut self.city_ending {
            if matches!(ending.beat, CityEndBeat::Dialogue) {
                ending.beat = CityEndBeat::RestLead(15);
                return true;
            }
        }
        false
    }

    /// Finish the campfire scene, without marking the campaign or chapter save.
    pub fn city_campfire_finish(&mut self) -> bool {
        if let Some(ending) = &mut self.city_ending {
            if matches!(ending.beat, CityEndBeat::FinalDialogue) {
                ending.beat = CityEndBeat::EndPause(18);
                return true;
            }
        }
        false
    }

    pub fn city_campfire_facing(&self) -> Option<Direction> {
        (self.city_campfire_phase() != CityCampfirePhase::Exploring).then_some(
            if self.grip.facing < 0 {
                Direction::Left
            } else {
                Direction::Right
            },
        )
    }

    pub fn city_campfire_visual(&self) -> Option<CityCampfireVisual> {
        let ending = self.city_ending?;
        let rest_age = match ending.beat {
            CityEndBeat::WaitForBird(age) => age,
            CityEndBeat::FinalDialogue | CityEndBeat::EndPause(_) | CityEndBeat::SceneFinished => {
                512
            }
            _ => 0,
        };
        let pose = match ending.beat {
            CityEndBeat::LightFire(25..=116) => Some(CityCampfirePose::Duck),
            _ if rest_age >= 26 => Some(CityCampfirePose::Sleep(rest_age - 26)),
            _ => None,
        };
        let bird = rest_age
            .checked_sub(268)
            .filter(|&age| age != 0)
            .map(|age| {
                let at = [
                    self.actor.horizontal.position() as f32,
                    self.actor.vertical.axis.position() as f32,
                ];
                let step = REFERENCE_DT * 0.5;
                let progress = (0..age.min(120)).fold(0.0, |p, _| (p + step).min(1.0));
                let left = 1.0 - progress;
                let t = 1.0 - left * left;
                let from = [at[0] + 88.0, at[1] - 200.0];
                ([from[0] - 87.0 * t, from[1] + 188.0 * t], age)
            });
        Some(CityCampfireVisual {
            fire: ending.fire,
            fire_age: ending.fire_age,
            pose,
            bird,
        })
    }

    fn sample_city_ending(&mut self) {
        let height = self.collider_height();
        let Some(ending) = &mut self.city_ending else {
            return;
        };
        let x = self.actor.horizontal.position();
        let y = self.actor.vertical.axis.position();
        if matches!(ending.beat, CityEndBeat::Pending) {
            ending.beat = CityEndBeat::Pause(31);
            self.grip.crouched = false;
            return;
        }
        if matches!(ending.beat, CityEndBeat::Exploring)
            && x.checked_sub(4)
                .zip(x.checked_add(4))
                .zip(y.checked_sub(height))
                .is_some_and(|((l, r), t)| ending.trigger.overlaps(l, t, r, y))
        {
            ending.beat = CityEndBeat::Pending;
        }
    }

    fn step_city_ending(&mut self, input: RoomInput) -> Option<RoomTick> {
        let mut ending = self.city_ending?;
        let (x, y) = (
            self.actor.horizontal.position(),
            self.actor.vertical.axis.position(),
        );
        let block = |probe, x: i32, y: i32| {
            x.checked_sub(self.bounds.left)
                .zip(y.checked_sub(self.bounds.top))
                .is_none_or(|(x, y)| self.collision.blocks_posture(probe, x, y, false))
        };
        let grounded = self
            .actor
            .vertical
            .is_grounded(|y| block(CollisionProbe::Ground, x, y))?;
        let mut actor = self.actor;
        let walking = matches!(
            ending.beat,
            CityEndBeat::Walk(_) | CityEndBeat::WalkToFire(_) | CityEndBeat::WalkToRest(_)
        );
        story::settle(&mut actor, grounded, walking, REFERENCE_DT);
        let (blocked_x, blocked_y) = actor.integrate_velocity(REFERENCE_DT, block)?;
        let drive = |walk: ScriptedWalk, actor: &mut NormalLocomotion| {
            walk.drive(actor, REFERENCE_DT, |at| {
                block(CollisionProbe::Horizontal, at, y)
            })
        };
        let start_walk = |target, actor: &mut NormalLocomotion| {
            let walk = ScriptedWalk::new(WalkTarget::Near(target), actor.horizontal.position());
            drive(walk, actor);
            walk
        };
        ending.beat = match ending.beat {
            CityEndBeat::Pause(0) => {
                self.grip.facing = 1;
                CityEndBeat::Walk(start_walk(ending.fire[0].checked_add(40)?, &mut actor))
            }
            CityEndBeat::Pause(ticks) => CityEndBeat::Pause(ticks - 1),
            CityEndBeat::Walk(walk) if drive(walk, &mut actor) => CityEndBeat::Walk(walk),
            CityEndBeat::Walk(_) => CityEndBeat::Settle(90),
            CityEndBeat::Settle(0) => {
                self.grip.facing = -1;
                CityEndBeat::Turn(30)
            }
            CityEndBeat::Settle(ticks) => CityEndBeat::Settle(ticks - 1),
            CityEndBeat::Turn(0) => CityEndBeat::Dialogue,
            CityEndBeat::Turn(ticks) => CityEndBeat::Turn(ticks - 1),
            CityEndBeat::RestLead(0) => {
                self.grip.facing = -1;
                CityEndBeat::WalkToFire(start_walk(ending.fire[0].checked_sub(12)?, &mut actor))
            }
            CityEndBeat::RestLead(ticks) => CityEndBeat::RestLead(ticks - 1),
            CityEndBeat::WalkToFire(walk) if drive(walk, &mut actor) => {
                CityEndBeat::WalkToFire(walk)
            }
            CityEndBeat::WalkToFire(_) => CityEndBeat::LightFire(131),
            CityEndBeat::LightFire(0) => {
                self.grip.facing = -1;
                CityEndBeat::WalkToRest(start_walk(ending.fire[0].checked_sub(24)?, &mut actor))
            }
            CityEndBeat::LightFire(ticks) => CityEndBeat::LightFire(ticks - 1),
            CityEndBeat::WalkToRest(walk) if drive(walk, &mut actor) => {
                CityEndBeat::WalkToRest(walk)
            }
            CityEndBeat::WalkToRest(_) => CityEndBeat::WaitForBird(0),
            CityEndBeat::WaitForBird(511) => CityEndBeat::FinalDialogue,
            CityEndBeat::WaitForBird(age) => CityEndBeat::WaitForBird(age + 1),
            CityEndBeat::EndPause(0) => CityEndBeat::SceneFinished,
            CityEndBeat::EndPause(ticks) => CityEndBeat::EndPause(ticks - 1),
            state => state,
        };
        if let Some(age) = &mut ending.fire_age {
            *age = age.saturating_add(1);
        } else if matches!(ending.beat, CityEndBeat::LightFire(86)) {
            ending.fire_age = Some(0);
        }
        self.previous_jump_held = input.jump_held;
        self.actor = actor;
        self.city_ending = Some(ending);
        Some(RoomTick {
            motion: LocomotionTick {
                before_move_grounded: grounded,
                jumped: false,
                blocked_x,
                blocked_y,
            },
            left_bounds: false,
            side_exit: None,
        })
    }

    /// Confirm during a pit death in the ordinary-room preview.
    pub fn confirm_pit_respawn(&mut self) {
        if self.is_fall_respawn() {
            self.confirm_respawn();
        }
    }

    /// Confirm before advancing the same ordinary-room update. Spike deaths
    /// ignore the press during the four initial raw updates of the death freeze.
    pub fn confirm_respawn(&mut self) {
        if self.ordinary_dash.is_some() {
            if let Recovery::Absent { ticks, fell, .. } = &mut self.recovery {
                if *fell || *ticks <= SPIKE_RELOAD_TICKS - 4 {
                    *ticks = (*ticks).min(RESPAWN_CONFIRM_TICKS);
                }
            }
        }
    }

    /// Whether the current absence was caused by falling below the room.
    pub fn is_fall_respawn(&self) -> bool {
        matches!(self.recovery, Recovery::Absent { fell: true, .. })
    }

    pub fn has_fall_lifecycle(&self) -> bool {
        self.fall_checkpoint.is_some()
    }

    /// Advance the story replay's actor and the optional fall lifecycle.
    /// Tick the bridge world separately after this call, including during absence.
    pub fn step_with_lifecycle(
        &mut self,
        map: &Map<'_>,
        input: RoomInput,
        grip: GripInput,
    ) -> Result<(RoomTick, LifecycleEvent), TerrainError> {
        self.advance_lifecycle(map, input, grip, Self::step_with_story)
    }

    /// Run the measured bridge lifecycle without enabling scripted story cues.
    pub fn step_playable_lifecycle(
        &mut self,
        map: &Map<'_>,
        input: RoomInput,
        grip: GripInput,
    ) -> Result<(RoomTick, LifecycleEvent), TerrainError> {
        self.advance_lifecycle(map, input, grip, Self::step_with_grip)
    }

    /// Optional prologue preview. Detect the authored bird and bring the
    /// ordinary actor step to a stop before the unimplemented dash lesson.
    /// The returned time is also the time to use for bridge tile updates.
    pub fn step_prologue_bridge(
        &mut self,
        map: &Map<'_>,
        input: RoomInput,
        grip: GripInput,
    ) -> Result<(RoomTick, LifecycleEvent, f32), TerrainError> {
        let dt = match (&mut self.bridge_rescue, self.recovery) {
            (Some(rescue), Recovery::Active) => rescue.advance(
                self.actor.horizontal.position(),
                self.actor.vertical.axis.position(),
                REFERENCE_DT,
            ),
            _ => REFERENCE_DT,
        };
        if dt == 0.0 {
            return Ok((
                RoomTick {
                    motion: LocomotionTick {
                        before_move_grounded: false,
                        jumped: false,
                        blocked_x: false,
                        blocked_y: false,
                    },
                    left_bounds: false,
                    side_exit: None,
                },
                LifecycleEvent::Active,
                dt,
            ));
        }
        let (row, phase) = self.advance_lifecycle(map, input, grip, |room, input, grip| {
            room.step_with_grip_dt(input, grip, dt, false)
        })?;
        Ok((row, phase, dt))
    }

    pub fn bridge_rescue_frozen(&self) -> bool {
        self.bridge_rescue.is_some_and(BridgeRescue::frozen)
    }

    /// Accept the fixed-direction prologue lesson after the rescue, not a
    /// general dash command. The UI owns the raw-clock prompt and binding.
    pub fn start_bridge_tutorial_dash(&mut self) -> bool {
        if !self.bridge_rescue_frozen() || self.bridge_dash.is_some() {
            return false;
        }
        self.actor.horizontal_speed = 0.0;
        self.actor.vertical.speed = 0.0;
        self.grip.facing = 1;
        self.grip.crouched = false;
        self.bridge_dash = Some(BridgeTutorialDash::default());
        true
    }

    /// Drive the regular open-air ending route without the ledge-climb
    /// alternative. Returns true once the player is still on the ground.
    pub fn step_bridge_tutorial_dash(&mut self) -> Result<bool, TerrainError> {
        const BAD: TerrainError = TerrainError("unsupported prologue dash movement");
        let mut dash = self.bridge_dash.ok_or(BAD)?;
        if dash == BridgeTutorialDash::Landed {
            return Ok(true);
        }
        let mut actor = self.actor;
        let blocked = |probe, x: i32, y: i32| {
            let (Some(x), Some(y)) = (
                x.checked_sub(self.bounds.left),
                y.checked_sub(self.bounds.top),
            ) else {
                return true;
            };
            self.collision.blocks_standing(probe, x, y)
        };
        let grounded = actor
            .vertical
            .is_grounded(|y| blocked(CollisionProbe::Ground, actor.horizontal.position(), y))
            .ok_or(BAD)?;
        dash.advance(&mut actor, grounded, REFERENCE_DT);
        let (blocked_x, blocked_y) = actor.integrate_velocity(REFERENCE_DT, blocked).ok_or(BAD)?;
        if blocked_x
            || blocked_y && matches!(dash, BridgeTutorialDash::Burst(_))
            || !self
                .bounds
                .contains(actor.horizontal.position(), actor.vertical.axis.position())
        {
            return Err(BAD);
        }
        self.actor = actor;
        self.bridge_dash = Some(dash);
        Ok(dash == BridgeTutorialDash::Landed)
    }

    pub fn bridge_tutorial_grounded(&self) -> bool {
        matches!(
            self.bridge_dash,
            Some(BridgeTutorialDash::Grounded | BridgeTutorialDash::Landed)
        )
    }

    fn step_dream_mirror(&mut self, input: RoomInput) -> Option<RoomTick> {
        let mut mirror = self.dream_mirror?;
        let MirrorBeat::Scene {
            age,
            side,
            mut settling,
            mut end,
        } = mirror.beat
        else {
            return None;
        };
        let age = age.checked_add(1)?;
        let goal = mirror.feet[0].checked_add(side * 8)?;
        let mut actor = self.actor;
        let blocks = |probe, x: i32, y: i32| {
            x.checked_sub(self.bounds.left)
                .zip(y.checked_sub(self.bounds.top))
                .is_none_or(|(x, y)| self.collision.blocks_posture(probe, x, y, false))
        };
        let grounded = actor
            .vertical
            .is_grounded(|y| blocks(CollisionProbe::Ground, actor.horizontal.position(), y))?;
        let mut pending_speed = None;
        if age >= MIRROR_WALK_CUE && !settling {
            let at_goal = i64::from(actor.horizontal.position()).abs_diff(i64::from(goal)) <= 4;
            if at_goal {
                settling = true;
            } else {
                // Script input changes speed after the player has consumed
                // the previous update's velocity for this part of the walk.
                pending_speed = Some(
                    (actor.horizontal_speed - side as f32 * (1000.0 * REFERENCE_DT))
                        .clamp(-90.0, 90.0),
                );
            }
        }
        story::settle(&mut actor, grounded, pending_speed.is_some(), REFERENCE_DT);
        let (blocked_x, blocked_y) = actor.integrate_velocity(REFERENCE_DT, blocks)?;
        if blocked_x && pending_speed.is_some() {
            settling = true;
        } else if let Some(speed) = pending_speed {
            actor.horizontal_speed = speed;
        }
        if settling && end.is_none() && actor.horizontal_speed == 0.0 {
            // The authored reflection sequence takes two additional
            // updates when it starts from the right-hand approach.
            let delay = MIRROR_RELEASE_AFTER_SETTLING + if side > 0 { 2 } else { 0 };
            end = Some(age.checked_add(delay)?);
        }
        if end == Some(age) {
            if !blocks(
                CollisionProbe::Horizontal,
                goal,
                actor.vertical.axis.position(),
            ) {
                actor.horizontal = PixelAxis::from_snapshot(goal, actor.horizontal.remainder())?;
            }
            actor.horizontal_speed = 0.0;
            actor.vertical.speed = 0.0;
            if let Some(control) = &mut self.ordinary_dash {
                *control = DashControl {
                    dream_unlocked: true,
                    ..DashControl::default()
                };
            }
        }
        mirror.beat = MirrorBeat::Scene {
            age,
            side,
            settling,
            end,
        };
        self.dream_mirror = Some(mirror);
        self.actor = actor;
        self.previous_jump_held = input.jump_held;
        self.grip.facing = -side;
        Some(RoomTick {
            motion: LocomotionTick {
                before_move_grounded: grounded,
                jumped: false,
                blocked_x,
                blocked_y,
            },
            left_bounds: false,
            side_exit: None,
        })
    }

    fn advance_lifecycle(
        &mut self,
        map: &Map<'_>,
        input: RoomInput,
        grip: GripInput,
        move_actor: impl FnOnce(&mut Self, RoomInput, GripInput) -> Option<RoomTick>,
    ) -> Result<(RoomTick, LifecycleEvent), TerrainError> {
        let event = match self.recovery {
            Recovery::Active if self.refill_freeze > 0 => {
                self.refill_freeze -= 1;
                LifecycleEvent::Active
            }
            Recovery::Active if self.old_site_wake.is_some() => {
                self.old_site_wake = self
                    .old_site_wake
                    .and_then(|age| (age + 1 < OLD_SITE_WAKE_TICKS).then_some(age + 1));
                self.previous_jump_held = input.jump_held;
                return Ok((
                    RoomTick {
                        motion: LocomotionTick {
                            before_move_grounded: true,
                            jumped: false,
                            blocked_x: false,
                            blocked_y: false,
                        },
                        left_bounds: false,
                        side_exit: None,
                    },
                    LifecycleEvent::Active,
                ));
            }
            Recovery::Active => {
                if self.dream_mirror_cinematic() {
                    let row = self
                        .step_dream_mirror(input)
                        .ok_or(TerrainError("invalid dream mirror motion"))?;
                    return Ok((row, LifecycleEvent::Active));
                }
                if self.city_campfire_phase() != CityCampfirePhase::Exploring {
                    let row = self
                        .step_city_ending(input)
                        .ok_or(TerrainError("invalid City ending motion"))?;
                    return Ok((row, LifecycleEvent::Active));
                }
                let handing_off = self.up_handoff.is_some()
                    || self.down_handoff.is_some()
                    || self.horizontal_handoff.is_some();
                let dash_frozen = self
                    .ordinary_dash
                    .is_some_and(DashControl::freezes_world_next);
                self.zip_lift.age();
                let mut row =
                    move_actor(self, input, grip).ok_or(TerrainError("invalid actor movement"))?;
                if !handing_off
                    && !row.left_bounds
                    && row.side_exit.is_none()
                    && self.advance_zip_movers()?
                {
                    row.left_bounds = !self.in_bounds();
                    row.side_exit = self.side_exit();
                    self.ended = row.left_bounds || row.side_exit.is_some();
                }
                if !handing_off && !row.left_bounds && row.side_exit.is_none() {
                    self.advance_crumble_blocks()?;
                }
                // Level bounds are sampled after player movement, before a
                // falling solid's later support displacement on this tick.
                if !handing_off
                    && !dash_frozen
                    && row.side_exit.is_none()
                    && (!row.left_bounds || self.riding_falling_block())
                {
                    self.advance_falling_blocks()?;
                }
                if !handing_off && !dash_frozen && !row.left_bounds && row.side_exit.is_none() {
                    self.update_spike_checkpoint();
                    if self.ordinary_dash.is_some() && !self.dream_dash_unlocked() {
                        let height = self.collider_height();
                        if let Some(mirror) = &mut self.dream_mirror {
                            mirror.observe(
                                self.actor.horizontal.position(),
                                self.actor.vertical.axis.position(),
                                height,
                            );
                        }
                    }
                }
                let spike_death = self
                    .spike_checkpoint
                    .as_ref()
                    .filter(|p| !handing_off && p.field.touches(self.actor, self.grip.crouched));
                let x = self.actor.horizontal.position();
                let fall_death = self.fall_checkpoint_at(x).filter(|p| {
                    !handing_off
                        && row.left_bounds
                        && p.passed(self.actor.vertical.axis.position(), self.collider_height())
                });
                let death = if self.ordinary_dash.is_some_and(|c| c.dream_crash) {
                    let level = Self::find_room(map, &self.name)?;
                    let spawn = nearest_spawn(level, self.bounds, self.entry)
                        .ok_or(TerrainError("missing dream dash respawn"))?;
                    Some((SPIKE_RELOAD_TICKS, spawn))
                } else {
                    None
                }
                .or_else(|| spike_death.map(|p| (SPIKE_RELOAD_TICKS, p.spawn)))
                .or_else(|| fall_death.map(|p| (DEATH_RELOAD_TICKS, p.spawn)));
                if let Some((ticks, spawn)) = death {
                    self.actor.horizontal_speed = 0.0;
                    self.actor.vertical.speed = 0.0;
                    self.recovery = Recovery::Absent {
                        ticks,
                        spawn,
                        fell: spike_death.is_none(),
                    };
                    row.left_bounds = false;
                    row.side_exit = None;
                    return Ok((row, LifecycleEvent::Died));
                }
                if !handing_off && !row.left_bounds && row.side_exit.is_none() {
                    self.bounce_from_floor_spring()?;
                    if !dash_frozen {
                        self.advance_dash_refills();
                    }
                }
                if !handing_off && !dash_frozen && !row.left_bounds && row.side_exit.is_none() {
                    self.sample_city_ending();
                }
                return Ok((row, LifecycleEvent::Active));
            }
            Recovery::Absent {
                ticks: 1,
                spawn: [x, y],
                ..
            } => {
                let mut fresh = Self::load(
                    map,
                    &self.name,
                    NormalLocomotion {
                        horizontal: PixelAxis::new(x),
                        horizontal_speed: 0.0,
                        vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
                    },
                )?;
                if self.ordinary_dash.is_some() {
                    fresh.enable_ordinary_dash();
                }
                fresh.timed_side_handoffs = self.timed_side_handoffs;
                if self.spike_checkpoint.is_some() {
                    fresh.enable_spike_respawn(map)?;
                }
                if self.floor_springs.is_some() {
                    fresh.enable_floor_springs(map)?;
                }
                if self.zip_movers.is_some() {
                    fresh.enable_zip_movers(map)?;
                }
                if self.collision.crumbles.is_some() {
                    fresh.enable_crumble_blocks(map)?;
                }
                if self.falling_blocks.is_some() {
                    fresh.enable_falling_blocks(map)?;
                }
                if self.collision.dormant_dreams.is_some() {
                    fresh.enable_dormant_dream_blocks(map)?;
                    if self.ordinary_dash.is_some_and(|c| c.dream_unlocked) {
                        fresh.enable_dream_dash(map)?;
                    }
                }
                if self.city_ending.is_some() {
                    fresh.enable_city_ending(map)?;
                }
                fresh.restore_dash_blocks_from(self, map)?;
                if self.dash_refills.is_some() {
                    fresh.enable_dash_refills(map)?;
                }
                if self.lifecycle_enabled {
                    fresh.enable_fall_lifecycle(map);
                }
                if self.bridge_simulation.is_some() {
                    fresh.enable_bridge_collapse()?;
                }
                if self.jump_buffer.is_some() {
                    fresh.enable_buffered_jump();
                }
                fresh.story_completed = self.story_completed;
                fresh.recovery = Recovery::Recovering(RESPAWN_LOCK_TICKS);
                *self = fresh;
                LifecycleEvent::Spawned
            }
            Recovery::Absent { ticks, spawn, fell } => {
                self.recovery = Recovery::Absent {
                    ticks: ticks - 1,
                    spawn,
                    fell,
                };
                LifecycleEvent::Absent
            }
            Recovery::Recovering(0) => {
                self.previous_jump_held = input.jump_held;
                self.recovery = Recovery::Active;
                LifecycleEvent::ControlsReady
            }
            Recovery::Recovering(remaining) => {
                self.previous_jump_held = input.jump_held;
                self.recovery = Recovery::Recovering(remaining - 1);
                LifecycleEvent::Recovering
            }
        };
        let ground = !matches!(event, LifecycleEvent::Absent)
            && self
                .actor
                .horizontal
                .position()
                .checked_sub(self.bounds.left)
                .zip(
                    self.actor
                        .vertical
                        .axis
                        .position()
                        .checked_sub(self.bounds.top)
                        .and_then(|y| y.checked_add(1)),
                )
                .is_some_and(|(x, y)| self.collision.blocks_standing(CollisionProbe::Ground, x, y));
        Ok((
            RoomTick {
                motion: LocomotionTick {
                    before_move_grounded: ground,
                    jumped: false,
                    blocked_x: false,
                    blocked_y: false,
                },
                left_bounds: false,
                side_exit: None,
            },
            event,
        ))
    }

    fn riding_falling_block(&self) -> bool {
        let x = i64::from(self.actor.horizontal.position()) - i64::from(self.bounds.left);
        let y = i64::from(self.actor.vertical.axis.position()) - i64::from(self.bounds.top);
        self.actor.vertical.speed >= 0.0
            && self.collision.falling_solids.iter().flatten().any(|r| {
                y == i64::from(r.top) && x - 4 < i64::from(r.right) && x + 4 > i64::from(r.left)
            })
    }

    fn advance_falling_blocks(&mut self) -> Result<(), TerrainError> {
        const BAD: TerrainError = TerrainError("falling block coordinate overflow");
        let Some(blocks) = &mut self.falling_blocks else {
            return Ok(());
        };
        let bottom = self
            .bounds
            .runtime_bottom()
            .and_then(|b| b.checked_sub(self.bounds.top))
            .ok_or(BAD)?;
        let x = i64::from(self.actor.horizontal.position()) - i64::from(self.bounds.left);
        for (index, (block, solid)) in blocks
            .iter_mut()
            .zip(&mut self.collision.falling_solids)
            .enumerate()
        {
            let y = i64::from(self.actor.vertical.axis.position()) - i64::from(self.bounds.top);
            let ridden = solid.is_some_and(|r| {
                self.actor.vertical.speed >= 0.0
                    && y == i64::from(r.top)
                    && x - 4 < i64::from(r.right)
                    && x + 4 > i64::from(r.left)
            });
            let delta = block
                .advance(ridden, &self.collision.terrain, bottom, REFERENCE_DT)
                .ok_or(BAD)?;
            let previous_solid = *solid;
            *solid = block.solid();
            if delta != 0 || previous_solid.is_some() != solid.is_some() {
                if let Some(checkpoint) = &mut self.spike_checkpoint {
                    checkpoint.field.move_falling(index, delta, solid.is_some());
                }
            }
            if ridden && delta != 0 {
                let axis = self.actor.vertical.axis;
                let next = axis.position().checked_add(delta).ok_or(BAD)?;
                self.actor.vertical.axis =
                    PixelAxis::from_snapshot(next, axis.remainder()).ok_or(BAD)?;
            }
        }
        Ok(())
    }

    fn advance_crumble_blocks(&mut self) -> Result<(), TerrainError> {
        const BAD: TerrainError = TerrainError("crumble player coordinate overflow");
        if self.collision.crumbles.as_ref().is_none_or(Vec::is_empty) {
            return Ok(());
        }
        let x = self
            .actor
            .horizontal
            .position()
            .checked_sub(self.bounds.left)
            .ok_or(BAD)?;
        let y = self
            .actor
            .vertical
            .axis
            .position()
            .checked_sub(self.bounds.top)
            .ok_or(BAD)?;
        let actor = SolidRect {
            left: x.checked_sub(4).ok_or(BAD)?,
            right: x.checked_add(4).ok_or(BAD)?,
            top: y.checked_sub(self.collider_height()).ok_or(BAD)?,
            bottom: y,
        };
        self.collision.advance_crumbles(actor);
        Ok(())
    }

    /// The mover advances after the player. A supported rider receives
    /// integer displacement without spending the actor's fractional carry.
    fn advance_zip_movers(&mut self) -> Result<bool, TerrainError> {
        const BAD: TerrainError = TerrainError("zip mover coordinate overflow");
        let Some(motors) = &mut self.zip_movers else {
            return Ok(false);
        };
        let crouched = self.grip.crouched;
        let origin = [self.bounds.left, self.bounds.top];
        let mut carried = false;
        for (i, motor) in motors.iter_mut().enumerate() {
            let from = motor.solid();
            let x = self
                .actor
                .horizontal
                .position()
                .checked_sub(self.bounds.left)
                .ok_or(BAD)?;
            let y = self
                .actor
                .vertical
                .axis
                .position()
                .checked_sub(self.bounds.top)
                .ok_or(BAD)?;
            let rider = self.actor.vertical.speed >= 0.0 && from.supports(x, y);
            let before = motor.world_position(origin);
            // The motor arms after the player's landing settles, not
            // while a downward step merely reaches the top plane.
            motor.step(rider && self.actor.vertical.speed == 0.0);
            let to = motor.solid();
            self.collision.zip_solids[i] = None;
            if rider && from != to {
                let mut actor = self.actor;
                let x = move_zip_rider(&mut actor.horizontal, x, to.left - from.left, |x| {
                    self.collision
                        .blocks_posture(CollisionProbe::Horizontal, x, y, crouched)
                })
                .ok_or(BAD)?;
                move_zip_rider(&mut actor.vertical.axis, y, to.top - from.top, |y| {
                    self.collision.blocks_posture(
                        if to.top < from.top {
                            CollisionProbe::Up
                        } else {
                            CollisionProbe::Down
                        },
                        x,
                        y,
                        crouched,
                    )
                })
                .ok_or(BAD)?;
                self.actor = actor;
                self.zip_lift
                    .renew(before, motor.world_position(origin), to.top != from.top);
                carried = true;
            }
            self.collision.zip_solids[i] = Some(to);
        }
        Ok(carried)
    }

    fn bounce_from_floor_spring(&mut self) -> Result<(), TerrainError> {
        const BAD: TerrainError = TerrainError("invalid spring bounce displacement");
        let Some(spring) = self
            .floor_springs
            .iter()
            .flatten()
            .find(|spring| spring.catches(self.actor, self.grip.crouched))
            .copied()
        else {
            return Ok(());
        };
        let mut actor = self.actor;
        let x = actor
            .horizontal
            .position()
            .checked_sub(self.bounds.left)
            .ok_or(BAD)?;
        let rise = spring
            .top
            .checked_sub(actor.vertical.axis.position())
            .ok_or(BAD)?;
        actor
            .vertical
            .axis
            .advance_until_blocked(rise as f32, |y| {
                y.checked_sub(self.bounds.top)
                    .is_none_or(|y| self.collision.blocks_standing(CollisionProbe::Up, x, y))
            })
            .ok_or(BAD)?;
        actor.horizontal_speed = 0.0;
        actor.vertical.start_held_rise(-185.0);
        self.actor = actor;
        self.automatic_jump = true;
        self.grip.current = None;
        self.grip.stamina = 110.0;
        self.grip.slide_remaining = 1.2;
        if let Some(control) = &mut self.ordinary_dash {
            control.active = None;
            control.charged = true;
        }
        Ok(())
    }

    /// Call after actor movement, before drawing or the next actor update.
    /// With no player present, world updates can still release shaking planks.
    pub fn advance_bridge_world(
        &mut self,
        player_present: bool,
        dt: f32,
        sample: impl FnMut(f32, f32) -> f32,
    ) -> Vec<(usize, BridgeEvent)> {
        let x = player_present
            .then(|| {
                self.actor
                    .horizontal
                    .position()
                    .checked_sub(self.bounds.left)
            })
            .flatten()
            .map(|x| x as f32);
        self.bridge_simulation
            .as_mut()
            .map_or_else(Vec::new, |bridge| {
                bridge.advance(&mut self.collision, x, dt, sample)
            })
    }

    /// Drive ordinary movement and stationary-wall grip. Dynamic surfaces,
    /// jump/dash from a grip, and special regrabs are not supported.
    pub fn step_with_grip(&mut self, input: RoomInput, grip_input: GripInput) -> Option<RoomTick> {
        self.step_with_grip_dt(input, grip_input, REFERENCE_DT, false)
    }

    /// Turn on the stationary-room dash preview, independent of scripted scenes.
    pub fn enable_ordinary_dash(&mut self) {
        self.ordinary_dash.get_or_insert_with(DashControl::default);
    }

    /// Keep the front end's lateral transition clock in the room runner.
    pub fn enable_timed_side_handoffs(&mut self) {
        self.timed_side_handoffs = true;
    }

    pub fn has_ordinary_dash(&self) -> bool {
        self.ordinary_dash.is_some()
    }

    /// Drive preview dash or ordinary movement. The charge refills on the
    /// ground; caller passes a button edge, not its held state.
    pub fn step_with_dash(
        &mut self,
        input: RoomInput,
        grip: GripInput,
        pressed: bool,
    ) -> Option<RoomTick> {
        self.step_dash_button(input, grip, pressed, None)
    }

    fn step_dream_flight(
        &mut self,
        mut control: DashControl,
        input: RoomInput,
    ) -> Option<RoomTick> {
        let mut actor = self.actor;
        let mut motion = LocomotionTick {
            before_move_grounded: false,
            jumped: false,
            blocked_x: false,
            blocked_y: false,
        };
        if control.dream_hitstop > 0 {
            control.dream_hitstop -= 1;
        } else {
            let time = (control.dream_flight? - REFERENCE_DT).max(0.0);
            actor
                .horizontal
                .advance(actor.horizontal_speed * REFERENCE_DT)?;
            actor
                .vertical
                .axis
                .advance(actor.vertical.speed * REFERENCE_DT)?;
            let collision = &self.collision;
            let bounds = self.bounds;
            let local = |x: i32, y: i32| x.checked_sub(bounds.left).zip(y.checked_sub(bounds.top));
            let solid = |x, y| {
                local(x, y).is_none_or(|(x, y)| {
                    collision.blocks_posture(CollisionProbe::Horizontal, x, y, false)
                })
            };
            let x = actor.horizontal.position();
            let y = actor.vertical.axis.position();
            let inside =
                local(x, y).is_some_and(|(x, y)| collision.stationary_dream_posture(x, y, false));
            if inside {
                control.dream_flight = Some(time);
            } else {
                if solid(x, y) {
                    // Preserve carry while searching the four quadrants of a tight exit.
                    let corner = (1..=5)
                        .flat_map(|dx| {
                            [-dx, dx].into_iter().flat_map(move |dx| {
                                (1..=5).flat_map(move |dy| [(dx, -dy), (dx, dy)])
                            })
                        })
                        .find(|&(dx, dy)| {
                            x.checked_add(dx)
                                .zip(y.checked_add(dy))
                                .is_some_and(|(x, y)| !solid(x, y))
                        });
                    if let Some((dx, dy)) = corner {
                        actor.horizontal = PixelAxis::from_snapshot(
                            x.checked_add(dx)?,
                            actor.horizontal.remainder(),
                        )?;
                        actor.vertical.axis = PixelAxis::from_snapshot(
                            y.checked_add(dy)?,
                            actor.vertical.axis.remainder(),
                        )?;
                    } else {
                        control.dream_crash = true;
                    }
                }
                if control.dream_crash {
                    control.dream_flight = None;
                } else if time == 0.0 {
                    let side = i32::from(actor.horizontal_speed > 0.0)
                        - i32::from(actor.horizontal_speed < 0.0);
                    if side != 0 {
                        let x = actor.horizontal.position();
                        let y = actor.vertical.axis.position();
                        if solid(x.checked_sub(5 * side)?, y) {
                            actor
                                .horizontal
                                .advance_until_blocked((-5 * side) as f32, |x| solid(x, y))?;
                        }
                    }
                    // Leaving flight switches back to regular collision in this same update.
                    (motion.blocked_x, motion.blocked_y) =
                        actor.integrate_velocity(REFERENCE_DT, |probe, x, y| {
                            local(x, y)
                                .is_none_or(|(x, y)| collision.blocks_posture(probe, x, y, false))
                        })?;
                    if side != 0 {
                        actor.vertical.advance_ground_grace(true, REFERENCE_DT);
                    }
                    self.automatic_jump = true;
                    self.grip.stamina = 110.0;
                    control.charged = true;
                    control.cooldown = 0.0;
                    control.refill_delay = 0.0;
                    control.dream_flight = None;
                    control.dream_hitstop = 3;
                } else {
                    control.dream_flight = Some(time);
                }
            }
        }
        self.actor = actor;
        self.ordinary_dash = Some(control);
        self.previous_jump_held = input.jump_held;
        let left_bounds = !self.in_bounds();
        let side_exit = self.side_exit();
        self.ended = left_bounds || side_exit.is_some();
        Some(RoomTick {
            motion,
            left_bounds,
            side_exit,
        })
    }

    fn step_dash_button(
        &mut self,
        input: RoomInput,
        grip: GripInput,
        pressed: bool,
        held: Option<bool>,
    ) -> Option<RoomTick> {
        let Some(mut control) = self.ordinary_dash else {
            return self.step_with_grip(input, grip);
        };
        if let Some(handoff) = self.up_handoff {
            return self.step_up_handoff(handoff, input.jump_held);
        }
        if let Some(handoff) = self.down_handoff {
            return self.step_down_handoff(handoff, input.jump_held);
        }
        if let Some(handoff) = self.horizontal_handoff {
            return self.step_horizontal_handoff(handoff, input.jump_held);
        }
        if self.ended || !(self.in_bounds() || self.riding_falling_block()) {
            return None;
        }
        if control.dream_flight.is_some() || control.dream_hitstop > 0 {
            return self.step_dream_flight(control, input);
        }
        if let Some(held) = held {
            control.button_buffer = if pressed {
                0.08
            } else if held {
                (control.button_buffer - REFERENCE_DT).max(0.0)
            } else {
                0.0
            };
        }
        let pressed = pressed || held.is_some() && control.button_buffer > 0.0;
        let collision = &self.collision;
        let bounds = self.bounds;
        let crouched = self.grip.crouched;
        let block_at = |probe, x: i32, y: i32, crouched| {
            let (Some(x), Some(y)) = (x.checked_sub(bounds.left), y.checked_sub(bounds.top)) else {
                return true;
            };
            collision.blocks_posture(probe, x, y, crouched)
        };
        let blocked = |probe, x, y| block_at(probe, x, y, crouched);
        let mut actor = self.actor;
        let grounded = actor
            .vertical
            .is_grounded(|y| blocked(CollisionProbe::Ground, actor.horizontal.position(), y))?;
        let mut motion = LocomotionTick {
            before_move_grounded: grounded,
            jumped: false,
            blocked_x: false,
            blocked_y: false,
        };
        let dash_frozen = control.active.is_some_and(|dash| dash.freezes_world_next());
        let grounded_jump = control
            .active
            .and_then(|d| d.horizontal_side())
            .filter(|_| {
                grounded
                    && input.jump_held
                    && !self.previous_jump_held
                    && self.zip_lift.boost() == [0.0; 2]
                    && !block_at(
                        CollisionProbe::Horizontal,
                        actor.horizontal.position(),
                        actor.vertical.axis.position(),
                        false,
                    )
            });
        let wall_kick = (grounded_jump.is_none()
            && control
                .active
                .and_then(|dash| dash.horizontal_side())
                .is_some()
            && !dash_frozen
            && input.jump_held
            && !self.previous_jump_held
            && !grip.held
            && !crouched
            && !actor.vertical.can_ground_jump(grounded, REFERENCE_DT)
            && self.zip_lift.boost() == [0.0; 2])
            .then(|| {
                let x = actor.horizontal.position();
                let y = actor.vertical.axis.position();
                [1_i32, -1].into_iter().find(|&side| {
                    let shift = i64::from(x) + i64::from(side * 2);
                    shift - 4 >= i64::from(bounds.left)
                        && shift + 4 < i64::from(bounds.right)
                        && x.checked_add(side * 3)
                            .and_then(|x| x.checked_sub(bounds.left))
                            .zip(y.checked_sub(bounds.top))
                            .is_some_and(|(x, y)| collision.tile_blocks_posture(x, y, false))
                })
            })
            .flatten();
        let reset_force = wall_kick.is_some()
            && if self.grip.forced_move > 0.0 {
                self.grip.forced_direction != Direction::Neutral
            } else {
                input.direction != Direction::Neutral
            };
        if let Some(side) = grounded_jump.or(wall_kick) {
            if wall_kick.is_some() {
                let away = if side > 0 {
                    Direction::Left
                } else {
                    Direction::Right
                };
                if reset_force {
                    self.grip.forced_move = 0.16;
                    self.grip.forced_direction = away;
                }
                actor.horizontal_speed = -130.0 * side as f32;
                actor
                    .vertical
                    .update_fall_cap(grip.motion == ClimbMotion::Down, REFERENCE_DT);
                actor.vertical.start_wall_jump();
            } else {
                actor.horizontal_speed = side as f32 * if crouched { 325.0 } else { 260.0 };
                actor
                    .vertical
                    .start_held_rise(if crouched { -52.5 } else { -105.0 });
                self.grip.facing = side;
            }
            self.grip.crouched = false;
            self.grip.slide_remaining = 1.2;
            self.automatic_jump = false;
            self.jump_buffer = self.jump_buffer.map(|_| 0.0);
            control.active = None;
            control.floor_snap_updates = 0;
            control.cooldown = (control.cooldown - REFERENCE_DT).max(0.0);
            control.refill_delay = (control.refill_delay - REFERENCE_DT).max(0.0);
            motion.jumped = true;
            (motion.blocked_x, motion.blocked_y) = actor
                .integrate_velocity(REFERENCE_DT, |probe, x, y| block_at(probe, x, y, false))?;
        } else if let Some(mut dash) = control.active {
            if dash.uses_grounded_duck() && !dash_frozen {
                actor.vertical.advance_ground_grace(grounded, REFERENCE_DT);
            }
            let bursting = dash.next_is_burst();
            let tile_contact = Cell::new(false);
            let dream_contact = Cell::new(None);
            let before_move = actor;
            let phase = dash.step_with_room_contact(
                &mut actor,
                DashAim {
                    horizontal: input.direction,
                    vertical: match grip.motion {
                        ClimbMotion::Up => VerticalAim::Up,
                        ClimbMotion::Hold => VerticalAim::Neutral,
                        ClimbMotion::Down => VerticalAim::Down,
                    },
                },
                |probe, x, y| {
                    let hit = blocked(probe, x, y);
                    if hit
                        && control.dream_unlocked
                        && bursting
                        && !crouched
                        && dream_contact.get().is_none()
                        && x.checked_sub(bounds.left)
                            .zip(y.checked_sub(bounds.top))
                            .is_some_and(|(x, y)| {
                                collision.stationary_dream_posture(x, y, false)
                                    && !collision.non_dream_posture(x, y, false)
                            })
                    {
                        dream_contact.set(Some(probe));
                    }
                    if hit && probe == CollisionProbe::Horizontal {
                        tile_contact.set(
                            x.checked_sub(bounds.left)
                                .zip(y.checked_sub(bounds.top))
                                .is_some_and(|(x, y)| {
                                    collision.tile_blocks_posture(x, y, crouched)
                                }),
                        );
                    }
                    hit
                },
            )?;
            if !matches!(phase, DashTick::Freeze(_)) {
                control.cooldown = (control.cooldown - REFERENCE_DT).max(0.0);
                control.refill_delay = (control.refill_delay - REFERENCE_DT).max(0.0);
            }
            if let Some(probe) = dream_contact.get() {
                let [x, y] = dash.resolved_aim();
                if probe == CollisionProbe::Horizontal {
                    // A horizontal entry changes state before the vertical axis moves.
                    actor.vertical.axis = before_move.vertical.axis;
                }
                actor.horizontal_speed = 240.0 * x;
                actor.vertical.speed = 240.0 * y;
                self.grip.stamina = 110.0;
                self.grip.wall_retention = None;
                control.active = None;
                control.dream_flight = Some(0.1);
                self.actor = actor;
                self.ordinary_dash = Some(control);
                self.previous_jump_held = input.jump_held;
                return Some(RoomTick {
                    motion,
                    left_bounds: false,
                    side_exit: None,
                });
            }
            if let DashTick::Contact {
                horizontal,
                vertical,
            } = phase
            {
                motion.blocked_x = horizontal;
                motion.blocked_y = vertical;
                if bursting && horizontal && !crouched {
                    if let Some(side) = dash.horizontal_side() {
                        let x = actor
                            .horizontal
                            .position()
                            .checked_sub(bounds.left)
                            .and_then(|x| x.checked_add(side));
                        let y = actor.vertical.axis.position().checked_sub(bounds.top);
                        if let (Some(x), Some(y)) = (x, y) {
                            if let Some(block) = self.collision.break_horizontal_dash_block(x, y) {
                                if let Some(id) = block.persistent_id {
                                    self.broken_dash_blocks
                                        .entry(self.name.clone())
                                        .or_default()
                                        .insert(id);
                                }
                                // Contact already integrated this tick; rise begins next tick.
                                actor.horizontal_speed = -120.0 * side as f32;
                                actor.vertical.start_rebound();
                                self.automatic_jump = true;
                            }
                        }
                    }
                }
            }
            let tile_side = tile_contact.get()
                && matches!(
                    phase,
                    DashTick::Contact {
                        horizontal: true,
                        vertical: false
                    }
                );
            if phase == DashTick::Exit || tile_side && !dash.has_remaining_ticks() {
                // A free dash leaves automatic jump enabled until landing or
                // another launch. Near the apex the normal gravity step still
                // treats Jump as held, even if the player released the button.
                self.automatic_jump = true;
                if phase == DashTick::Exit && !crouched && dash.horizontal_side().is_some() {
                    control.floor_snap_updates = 6;
                }
                if dash.uses_grounded_duck() && control.refill_delay == 0.0 {
                    let x = actor.horizontal.position().checked_sub(bounds.left)?;
                    let y = actor
                        .vertical
                        .axis
                        .position()
                        .checked_sub(bounds.top)?
                        .checked_add(1)?;
                    if actor.vertical.speed >= 0.0
                        && self
                            .collision
                            .blocks_posture(CollisionProbe::Ground, x, y, true)
                    {
                        control.charged = true;
                    }
                }
            }
            control.active = match phase {
                DashTick::Contact { .. } if tile_side && dash.has_remaining_ticks() => Some(dash),
                DashTick::Contact { .. } | DashTick::Exit => None,
                _ => Some(dash),
            };
        } else {
            control.cooldown = (control.cooldown - REFERENCE_DT).max(0.0);
            control.refill_delay = (control.refill_delay - REFERENCE_DT).max(0.0);
            if grounded && control.refill_delay == 0.0 {
                control.charged = true;
            }
            if pressed
                && control.charged
                && control.cooldown == 0.0
                && self.grip.current.is_none()
                && (!crouched || grounded && grip.motion != ClimbMotion::Up)
            {
                let facing = if self.grip.facing < 0 {
                    Direction::Left
                } else {
                    Direction::Right
                };
                let duck_start = grounded && (crouched || grip.motion == ClimbMotion::Down);
                if duck_start {
                    self.grip.crouched = true;
                }
                control.active = Some(if duck_start {
                    let dash = OrdinaryDash::start_grounded_duck(&mut actor, facing);
                    actor.vertical.advance_ground_grace(true, REFERENCE_DT);
                    dash
                } else {
                    OrdinaryDash::start(&mut actor, facing)
                });
                self.automatic_jump = false;
                self.grip.wall_retention = None;
                control.charged = false;
                control.cooldown = 0.2;
                control.refill_delay = 0.1;
                control.floor_snap_updates = 0;
                control.button_buffer = 0.0;
                self.jump_buffer = self.jump_buffer.map(|_| 0.0);
            } else {
                let floor_snap = control.floor_snap_updates > 0;
                control.floor_snap_updates = control.floor_snap_updates.saturating_sub(1);
                let row = self.step_with_grip_dt(input, grip, REFERENCE_DT, floor_snap)?;
                if row.motion.jumped {
                    control.floor_snap_updates = 0;
                }
                self.ordinary_dash = Some(control);
                return Some(row);
            }
        }
        // A wall jump or climb hop can leave horizontal input locked.
        // Dash simulation ages that lock, but its three raw hitstop ticks do not.
        if !dash_frozen && !reset_force {
            self.grip.forced_move = (self.grip.forced_move - REFERENCE_DT).max(0.0);
        }
        self.ordinary_dash = Some(control);
        self.actor = actor;
        self.previous_jump_held = input.jump_held;
        let left_bounds = !self.in_bounds();
        let side_exit = self.side_exit();
        self.ended = left_bounds || side_exit.is_some();
        Some(RoomTick {
            motion,
            left_bounds,
            side_exit,
        })
    }

    fn step_with_grip_dt(
        &mut self,
        input: RoomInput,
        grip_input: GripInput,
        dt: f32,
        dash_floor_snap: bool,
    ) -> Option<RoomTick> {
        if self.ended || !(self.in_bounds() || self.riding_falling_block()) {
            return None;
        }
        let mut actor = self.actor;
        let mut grip = self.grip;
        let collision = &self.collision;
        let bounds = self.bounds;
        let local =
            |x: i32, y: i32| Some((x.checked_sub(bounds.left)?, y.checked_sub(bounds.top)?));
        let block_at = |probe, x, y, crouched| {
            let Some((x, y)) = local(x, y) else {
                return true;
            };
            collision.blocks_posture(probe, x, y, crouched)
        };
        let blocked = |probe, x, y| block_at(probe, x, y, false);
        let solid = |x, y| blocked(CollisionProbe::Horizontal, x, y);
        let x = actor.horizontal.position();
        let y = actor.vertical.axis.position();
        let grounded = actor
            .vertical
            .is_grounded(|y| block_at(CollisionProbe::Ground, x, y, grip.crouched))?;
        let rising = input.jump_held && !self.previous_jump_held;
        let mut jump_buffer = self.jump_buffer.map(|remaining| {
            if rising {
                0.08
            } else if input.jump_held {
                (remaining - dt).max(0.0)
            } else {
                0.0
            }
        });
        let jump = JumpInput {
            pressed: jump_buffer.map_or(rising, |remaining| remaining > 0.0),
            held: input.jump_held || (self.automatic_jump && !grounded),
        };
        if grip.was_sliding {
            grip.slide_remaining = (grip.slide_remaining - dt).max(0.0);
            grip.was_sliding = false;
        }
        if grounded {
            grip.stamina = 110.0;
            grip.slide_remaining = 1.2;
        }
        let mut tick = LocomotionTick {
            before_move_grounded: grounded,
            jumped: false,
            blocked_x: false,
            blocked_y: false,
        };
        if let Some(mut climbing) = grip.current {
            let side = grip.facing;
            let wall_x = x.checked_add(side)?;
            let has_wall = solid(wall_x, y);
            let one_up = y.checked_sub(1)?;
            let ceiling = solid(x, one_up);
            let (lx, ly) = local(x, y)?;
            let hand_x = lx.checked_add(if side > 0 { 4 } else { -5 })?;
            let hand = |dy: i32| {
                collision
                    .terrain
                    .tile_is_solid(hand_x.div_euclid(8), ly.saturating_sub(dy).div_euclid(8))
            };
            let slips_if_idle = !hand(7) && !hand(11);
            let can_hop = grip_input.held
                && !jump.pressed
                && ((has_wall
                    && !ceiling
                    && grip_input.motion == ClimbMotion::Up
                    && climbing.lockout() - dt <= 0.0
                    && slips_if_idle)
                    || (!has_wall && climbing.speed < 0.0));
            if can_hop || !has_wall || !grip_input.held || jump.pressed {
                grip.current = None;
                if can_hop {
                    actor.vertical.speed = actor.vertical.speed.min(-120.0);
                    grip.hop_wait = if has_wall { side } else { 0 };
                    grip.forced_move = 0.2;
                    grip.forced_direction = Direction::Neutral;
                    if !has_wall {
                        actor.horizontal_speed = 100.0 * side as f32;
                    }
                }
                (tick.blocked_x, tick.blocked_y) = actor.integrate_velocity(dt, blocked)?;
            } else {
                let contact = ClimbContact {
                    grounded,
                    upward_blocked: ceiling,
                    slips_if_idle,
                    wall_below: solid(wall_x, y.checked_add(1)?),
                };
                let result = climbing.step(grip_input.motion, contact, dt, |ny| {
                    let probe = if ny < y {
                        CollisionProbe::Up
                    } else {
                        CollisionProbe::Down
                    };
                    blocked(probe, x, ny)
                })?;
                actor.vertical.axis = climbing.axis;
                actor.vertical.speed = climbing.speed;
                grip.stamina = climbing.stamina;
                grip.current = (!result.exhausted).then_some(climbing);
                tick.blocked_y = result.blocked;
            }
        } else {
            // The hop defers forward velocity until the standing collider clears
            // the wall. Briefly suppress horizontal input during this takeoff.
            if grip.hop_wait != 0 && !solid(x.checked_add(grip.hop_wait)?, y) {
                actor.horizontal_speed = 100.0 * grip.hop_wait as f32;
                grip.hop_wait = 0;
            }
            let forced = grip.forced_move > 0.0;
            grip.forced_move = (grip.forced_move - dt).max(0.0);
            let direction = if forced {
                grip.forced_direction
            } else {
                input.direction
            };
            if direction != Direction::Neutral {
                grip.facing = if direction == Direction::Left { -1 } else { 1 };
            }
            let side = grip.facing;
            if let Some((speed, timer)) = grip.wall_retention {
                let approach = if speed < 0.0 { -1 } else { 1 };
                grip.wall_retention = if actor.horizontal_speed * speed < 0.0 {
                    None
                } else if !solid(x.checked_add(approach)?, y) {
                    actor.horizontal_speed = speed;
                    None
                } else {
                    (timer > dt).then_some((speed, timer - dt))
                };
            }
            let may_attach = grip_input.held
                && !forced
                && !grip.crouched
                && grip.stamina >= 20.0
                && actor.vertical.speed >= 0.0
                && actor.horizontal_speed * side as f32 >= 0.0
                && x.checked_add(2 * side).is_some_and(|target| {
                    (bounds.left..bounds.right).contains(&target) && solid(target, y)
                });
            if may_attach {
                let snap = x.checked_add(side)?;
                if !solid(snap, y) {
                    actor.horizontal =
                        PixelAxis::from_snapshot(snap, actor.horizontal.remainder())?;
                }
                let mut climbing =
                    AttachedClimb::begin(actor.vertical.axis, actor.vertical.speed, grip.stamina)?;
                actor.vertical.start_grip(climbing.speed);
                actor.horizontal_speed = 0.0;
                (tick.blocked_x, tick.blocked_y) = actor.integrate_velocity(dt, blocked)?;
                climbing.axis = actor.vertical.axis;
                climbing.speed = actor.vertical.speed;
                grip.current = Some(climbing);
                grip.slide_remaining = 1.2;
            } else {
                let down = grip_input.motion == ClimbMotion::Down;
                if grounded {
                    grip.crouched = down || grip.crouched && solid(x, y);
                } else if grip.crouched
                    && actor.vertical.speed >= 0.0
                    && !actor.vertical.can_ground_jump(false, dt)
                    && !solid(x, y)
                {
                    // A falling duck can stand once the full-height hitbox fits.
                    grip.crouched = false;
                }
                let posture_collision = |probe, x, y| block_at(probe, x, y, grip.crouched);
                let toward = if grip.facing > 0 {
                    Direction::Right
                } else {
                    Direction::Left
                };
                let slide_cap = if !grounded
                    && !down
                    && !grip.crouched
                    && actor.vertical.speed >= 0.0
                    && grip.slide_remaining > 0.0
                    && (direction == toward || (direction == Direction::Neutral && grip_input.held))
                    && x.checked_add(side * 2).is_some_and(|target| {
                        i64::from(target) - 4 >= i64::from(bounds.left)
                            && i64::from(target) + 4 < i64::from(bounds.right)
                    })
                    && x.checked_add(side).is_some_and(|target| solid(target, y))
                {
                    grip.was_sliding = true;
                    // The reference Linux runtime keeps the multiply-add intermediate
                    // wider than the returned scalar at this call site.
                    let ratio = grip.slide_remaining / 1.2;
                    Some((160.0 - 140.0 * f64::from(ratio)) as f32)
                } else {
                    None
                };
                let climb_jump = self.ordinary_dash.is_some()
                    && grip_input.held
                    && grip.stamina > 0.0
                    && direction == toward
                    && self.zip_lift.boost() == [0.0; 2];
                let wall_jump = (jump.pressed
                    && (!grip_input.held || climb_jump)
                    && !grip.crouched
                    && !actor.vertical.can_ground_jump(grounded, dt))
                .then(|| {
                    [1_i32, -1].into_iter().find(|&side| {
                        let shift = i64::from(x) + i64::from(side * 2);
                        shift - 4 >= i64::from(bounds.left)
                            && shift + 4 < i64::from(bounds.right)
                            && x.checked_add(side * 3)
                                .is_some_and(|target| solid(target, y))
                    })
                })
                .flatten();
                if let Some(side) = wall_jump.filter(|&s| {
                    climb_jump
                        && s == grip.facing
                        && x.checked_add(s * 3)
                            .and_then(|target| local(target, y))
                            .is_some_and(|(tx, ty)| collision.tile_blocks_posture(tx, ty, false))
                }) {
                    let speed = linux_140_horizontal_speed(
                        actor.horizontal_speed,
                        direction,
                        RunContext::default(),
                        dt,
                    ) + 40.0 * side as f32;
                    actor.horizontal_speed = speed;
                    actor.vertical.update_fall_cap(down, dt);
                    actor.vertical.start_wall_jump();
                    grip.stamina -= 27.5;
                    tick.jumped = true;
                    (tick.blocked_x, tick.blocked_y) = actor.integrate_velocity(dt, blocked)?;
                    if tick.blocked_x && grip.wall_retention.is_none() {
                        grip.wall_retention = Some((speed, 0.06));
                    }
                } else if let Some(side) = wall_jump.filter(|_| !grip_input.held) {
                    let away = if side > 0 {
                        Direction::Left
                    } else {
                        Direction::Right
                    };
                    if direction != Direction::Neutral {
                        grip.forced_move = 0.16;
                        grip.forced_direction = away;
                    }
                    actor.horizontal_speed = -130.0 * side as f32;
                    actor.vertical.update_fall_cap(down, dt);
                    actor.vertical.start_wall_jump();
                    tick.jumped = true;
                    (tick.blocked_x, tick.blocked_y) = actor.integrate_velocity(dt, blocked)?;
                } else {
                    let dash_floor_snap = dash_floor_snap
                        && !grip.crouched
                        && !self.spike_checkpoint.as_ref().is_some_and(|checkpoint| {
                            (1..=3).any(|dy| {
                                let mut probe = actor;
                                y.checked_add(dy).is_none_or(|py| {
                                    probe.vertical.axis = PixelAxis::new(py);
                                    checkpoint.field.touches(probe, grip.crouched)
                                })
                            })
                        });
                    let hit_dream_wall = Cell::new(false);
                    let (step, speed) = actor.step_with_posture_sampled(
                        direction,
                        jump,
                        NormalPosture {
                            fast_fall: down,
                            crouched: grip.crouched,
                            dash_floor_snap,
                            slide_cap,
                            jump_lift: self.zip_lift.boost(),
                        },
                        dt,
                        |probe, x, y| {
                            let hit = posture_collision(probe, x, y);
                            if hit
                                && probe == CollisionProbe::Horizontal
                                && local(x, y).is_some_and(|(x, y)| {
                                    collision.dormant_dream_blocks_posture(x, y, grip.crouched)
                                })
                            {
                                hit_dream_wall.set(true);
                            }
                            hit
                        },
                    )?;
                    tick = step;
                    if tick.blocked_x && hit_dream_wall.get() && grip.wall_retention.is_none() {
                        grip.wall_retention = Some((speed, 0.06));
                    }
                }
            }
        }
        if tick.jumped {
            grip.slide_remaining = 1.2;
            if jump_buffer.is_some() {
                jump_buffer = Some(0.0);
            }
        }
        self.jump_buffer = jump_buffer;
        self.actor = actor;
        if grounded || tick.jumped || grip.current.is_some() {
            self.automatic_jump = false;
        }
        self.story_active = false;
        self.grip = grip;
        let motion = tick;
        self.previous_jump_held = input.jump_held;
        let left_bounds = !self.in_bounds();
        let side_exit = self.side_exit();
        self.ended = left_bounds || side_exit.is_some();
        Some(RoomTick {
            motion,
            left_bounds,
            side_exit,
        })
    }

    fn side_exit(&self) -> Option<SideExit> {
        let x = self.actor.horizontal.position();
        let y = self.actor.vertical.axis.position();
        if self.ordinary_dash.is_some()
            && !self.grip.crouched
            && self.actor.vertical.speed < 0.0
            && f64::from(y) + f64::from(self.actor.vertical.axis.remainder()) - 5.5
                < f64::from(self.bounds.top)
            && self.side_neighbor(SideExit::Up).is_some()
        {
            return Some(SideExit::Up);
        }
        if self.ordinary_dash.is_some()
            && !self.down_transition_disabled
            && y > self.bounds.runtime_bottom()?
            && self.side_neighbor(SideExit::Down).is_some()
            && !self.collision.blocks_posture(
                CollisionProbe::Horizontal,
                x.checked_sub(self.bounds.left)?,
                y.checked_sub(self.bounds.top)?.checked_add(4)?,
                self.grip.crouched,
            )
        {
            return Some(SideExit::Down);
        }
        if y >= self.bounds.bottom || y.checked_sub(self.collider_height())? < self.bounds.top {
            return None;
        }
        let dir = if x.checked_sub(4)? < self.bounds.left {
            SideExit::Left
        } else if x.checked_add(4)? > self.bounds.right {
            SideExit::Right
        } else {
            return None;
        };
        self.side_neighbor(dir).map(|_| dir)
    }

    fn side_neighbor(&self, side: SideExit) -> Option<&(String, Bounds)> {
        if side == SideExit::Up {
            let x = self.actor.horizontal.position();
            let candidates = self.neighbors.iter().filter(|(_, b)| {
                let left = i64::from(x) - 4;
                let right = i64::from(x) + 4;
                b.bottom == self.bounds.top
                    && left >= i64::from(b.left)
                    && right <= i64::from(b.right)
            });
            let mut candidates = candidates;
            let target = candidates.next()?;
            return candidates.next().is_none().then_some(target);
        }
        if side == SideExit::Down {
            let x = self.actor.horizontal.position();
            let y = self
                .actor
                .vertical
                .axis
                .position()
                .checked_sub((self.collider_height() + 1) / 2)?
                .checked_add(12)?;
            let mut candidates = self.neighbors.iter().filter(|(_, b)| {
                b.top >= self.bounds.runtime_bottom().unwrap_or(self.bounds.bottom)
                    && b.contains(x, y)
            });
            let target = candidates.next()?;
            return candidates.next().is_none().then_some(target);
        }
        let offset = if side == SideExit::Left { -8 } else { 8 };
        let target_x = self.actor.horizontal.position().checked_add(offset)?;
        let target_y = self
            .actor
            .vertical
            .axis
            .position()
            .checked_sub((self.collider_height() + 1) / 2)?;
        self.neighbors
            .iter()
            .find(|(_, b)| b.contains(target_x, target_y))
    }

    /// Build the next room at the end of an unobstructed side handoff.
    /// Immediate for compatibility unless the preview enables the timed lateral
    /// handoff. Camera and presentation effects are separate.
    pub fn enter_side_room(&self, map: &Map<'_>, side: SideExit) -> Result<Self, TerrainError> {
        if !self.ended || self.side_exit() != Some(side) {
            return Err(TerrainError("no matching pending side exit"));
        }
        let (name, bounds) = self
            .side_neighbor(side)
            .ok_or(TerrainError("side room not found"))?;
        if side == SideExit::Up {
            return self.enter_up_room(map, name, *bounds);
        }
        if side == SideExit::Down {
            return self.enter_down_room(map, name, *bounds);
        }
        let source_x = self.actor.horizontal.position();
        let target_x = match side {
            SideExit::Left => source_x.min(
                bounds
                    .right
                    .checked_sub(5)
                    .ok_or(TerrainError("invalid destination right margin"))?,
            ),
            SideExit::Right => source_x.max(
                bounds
                    .left
                    .checked_add(4)
                    .ok_or(TerrainError("invalid destination left margin"))?,
            ),
            SideExit::Up | SideExit::Down => unreachable!(),
        };
        let y = self.actor.vertical.axis.position().min(bounds.bottom - 1);
        let mut actor = self.actor;
        actor.horizontal = PixelAxis::new(target_x);
        actor.horizontal_speed = actor.horizontal_speed.round_ties_even();
        actor.vertical.finish_side_transition(y);
        let mut next = Self::load(map, name, actor)?;
        next.restore_dash_blocks_from(self, map)?;
        if self.falling_blocks.is_some() {
            next.enable_falling_blocks(map)?;
        }
        if self.collision.dormant_dreams.is_some() {
            next.enable_dormant_dream_blocks(map)?;
        }
        if self.dash_refills.is_some() {
            next.enable_dash_refills(map)?;
        }
        let local_y = y
            .checked_sub(bounds.top)
            .ok_or(TerrainError("invalid transition Y"))?;
        let source_y = y
            .checked_sub(self.bounds.top)
            .ok_or(TerrainError("invalid source transition Y"))?;
        let (start, end) = (source_x.min(target_x), source_x.max(target_x));
        if i64::from(end) - i64::from(start) > 16 {
            return Err(TerrainError("side exit spans a gap"));
        }
        for x in start..=end {
            let from_x = x
                .checked_sub(self.bounds.left)
                .ok_or(TerrainError("invalid source transition X"))?;
            let to_x = x
                .checked_sub(bounds.left)
                .ok_or(TerrainError("invalid transition X"))?;
            if self.collision.blocks_posture(
                CollisionProbe::Horizontal,
                from_x,
                source_y,
                self.grip.crouched,
            ) || next.collision.blocks_posture(
                CollisionProbe::Horizontal,
                to_x,
                local_y,
                self.grip.crouched,
            ) {
                return Err(TerrainError("side exit landing is obstructed"));
            }
        }
        next.previous_jump_held = self.previous_jump_held;
        next.jump_buffer = self.jump_buffer.map(|_| 0.0);
        if self.bridge_simulation.is_some() {
            next.enable_bridge_collapse()?;
        }
        if self.lifecycle_enabled {
            next.enable_fall_lifecycle(map);
        }
        next.grip.stamina = self.grip.stamina;
        next.grip.facing = self.grip.facing;
        next.grip.crouched = self.grip.crouched;
        next.story_completed = self.story_completed;
        next.timed_side_handoffs = self.timed_side_handoffs;
        if self.timed_side_handoffs
            && self.ordinary_dash.is_some()
            && self.actor.vertical.axis.position() == y
        {
            next.horizontal_handoff = Some(HorizontalHandoff {
                target_x,
                target_y: y,
                remaining: 40,
            });
            next.actor = self.actor;
            next.ordinary_dash = self.ordinary_dash.map(|control| DashControl {
                dream_flight: None,
                dream_hitstop: 0,
                button_buffer: 0.0,
                ..control
            });
            next.automatic_jump = self.automatic_jump;
        } else {
            next.ordinary_dash = self.ordinary_dash.map(|control| DashControl {
                active: None,
                dream_flight: None,
                dream_hitstop: 0,
                button_buffer: 0.0,
                ..control
            });
        }
        Ok(next)
    }

    fn enter_down_room(
        &self,
        map: &Map<'_>,
        name: &str,
        bounds: Bounds,
    ) -> Result<Self, TerrainError> {
        const INVALID: TerrainError = TerrainError("unsupported downward room handoff");
        let mut actor = self.actor;
        let x = actor.horizontal.position();
        let launch_y = actor.vertical.axis.position();
        let target_y = launch_y.max(bounds.top.checked_add(12).ok_or(INVALID)?);
        if target_y >= bounds.bottom || i64::from(target_y) - i64::from(launch_y) > 24 {
            return Err(INVALID);
        }
        actor.vertical.axis = PixelAxis::new(target_y);
        let mut next = Self::load(map, name, actor)?;
        next.restore_dash_blocks_from(self, map)?;
        if self.falling_blocks.is_some() {
            next.enable_falling_blocks(map)?;
        }
        if self.collision.dormant_dreams.is_some() {
            next.enable_dormant_dream_blocks(map)?;
        }
        if self.dash_refills.is_some() {
            next.enable_dash_refills(map)?;
        }
        for y in launch_y..=target_y {
            for room in [self, &next] {
                let x = x.checked_sub(room.bounds.left).ok_or(INVALID)?;
                let y = y.checked_sub(room.bounds.top).ok_or(INVALID)?;
                if room.collision.blocks_posture(
                    CollisionProbe::Horizontal,
                    x,
                    y,
                    self.grip.crouched,
                ) {
                    return Err(INVALID);
                }
            }
        }
        next.actor = self.actor;
        next.actor.vertical =
            NormalVertical::new(self.actor.vertical.axis, self.actor.vertical.speed.max(0.0));
        next.grip.stamina = self.grip.stamina;
        next.grip.crouched = self.grip.crouched;
        next.grip.facing = self.grip.facing;
        next.previous_jump_held = self.previous_jump_held;
        next.jump_buffer = self.jump_buffer.map(|_| 0.0);
        next.timed_side_handoffs = self.timed_side_handoffs;
        next.ordinary_dash = self.ordinary_dash.map(|control| DashControl {
            active: None,
            dream_flight: None,
            dream_hitstop: 0,
            button_buffer: 0.0,
            floor_snap_updates: 0,
            ..control
        });
        next.down_handoff = Some(DownHandoff {
            target_y,
            remaining: 40,
        });
        Ok(next)
    }

    fn enter_up_room(
        &self,
        map: &Map<'_>,
        name: &str,
        bounds: Bounds,
    ) -> Result<Self, TerrainError> {
        const INVALID: TerrainError = TerrainError("unsupported upward room handoff");
        let actor = self.actor;
        let x = actor.horizontal.position();
        let y = actor.vertical.axis.position();
        // An authored 184-pixel room has a 180-pixel traversable height.
        let trim = if i64::from(bounds.bottom) - i64::from(bounds.top) == 184 {
            4
        } else {
            0
        };
        let target_y = bounds.bottom.checked_sub(trim + 5).ok_or(INVALID)?;
        let gap = i64::from(y) - i64::from(target_y);
        if !(0..=24).contains(&gap) {
            return Err(INVALID);
        }
        let mut landing = actor;
        landing.vertical.axis = PixelAxis::new(target_y);
        let mut next = Self::load(map, name, landing)?;
        next.restore_dash_blocks_from(self, map)?;
        if self.falling_blocks.is_some() {
            next.enable_falling_blocks(map)?;
        }
        if self.collision.dormant_dreams.is_some() {
            next.enable_dormant_dream_blocks(map)?;
        }
        if self.dash_refills.is_some() {
            next.enable_dash_refills(map)?;
        }
        let to_x = x.checked_sub(bounds.left).ok_or(INVALID)?;
        let from_x = x.checked_sub(self.bounds.left).ok_or(INVALID)?;
        for step in target_y..=y {
            let from_y = step.checked_sub(self.bounds.top).ok_or(INVALID)?;
            let to_y = step.checked_sub(bounds.top).ok_or(INVALID)?;
            if self
                .collision
                .blocks_standing(CollisionProbe::Up, from_x, from_y)
                || next
                    .collision
                    .blocks_standing(CollisionProbe::Up, to_x, to_y)
            {
                return Err(INVALID);
            }
        }
        next.actor = actor;
        next.actor.horizontal_speed = 0.0;
        next.actor.vertical.start_wall_jump();
        next.ordinary_dash = self.ordinary_dash.map(|control| DashControl {
            active: None,
            cooldown: 0.2,
            dream_flight: None,
            dream_hitstop: 0,
            button_buffer: 0.0,
            ..control
        });
        next.timed_side_handoffs = self.timed_side_handoffs;
        next.up_handoff = Some(UpHandoff {
            target_y,
            remaining: 40,
        });
        next.previous_jump_held = self.previous_jump_held;
        next.jump_buffer = self.jump_buffer.map(|_| 0.0);
        next.grip.facing = self.grip.facing;
        Ok(next)
    }

    fn step_horizontal_handoff(
        &mut self,
        mut handoff: HorizontalHandoff,
        jump_held: bool,
    ) -> Option<RoomTick> {
        let x = self.actor.horizontal.position();
        let delta = handoff.target_x.checked_sub(x)?.signum();
        let x = x.checked_add(delta)?;
        let previous = self.actor.horizontal;
        if x == handoff.target_x {
            self.actor.horizontal = PixelAxis::new(x);
            self.actor.horizontal_speed = self.actor.horizontal_speed.round_ties_even();
            self.actor.vertical.finish_side_transition(handoff.target_y);
        } else {
            // The transition tween uses a float world position before it
            // snaps to the final pixel. Preserve that carry during the walk.
            let carry = if handoff.remaining == 40 {
                let base = previous.position() as f32;
                (base + previous.remainder()) - base
            } else {
                previous.remainder()
            };
            self.actor.horizontal = PixelAxis::from_snapshot(x, carry)?;
        }

        handoff.remaining = handoff.remaining.checked_sub(1)?;
        if handoff.remaining == 0 {
            self.horizontal_handoff = None;
            self.grip.stamina = 110.0;
            self.grip.slide_remaining = 1.2;
            if let Some(control) = &mut self.ordinary_dash {
                control.charged = true;
                control.refill_delay = 0.0;
            }
        } else {
            self.horizontal_handoff = Some(handoff);
        }
        self.previous_jump_held = jump_held;
        Some(RoomTick {
            motion: LocomotionTick {
                before_move_grounded: false,
                jumped: false,
                blocked_x: false,
                blocked_y: false,
            },
            left_bounds: false,
            side_exit: None,
        })
    }

    fn step_down_handoff(&mut self, mut handoff: DownHandoff, jump_held: bool) -> Option<RoomTick> {
        let axis = &mut self.actor.vertical.axis;
        if handoff.remaining == 40 {
            self.actor.horizontal = PixelAxis::new(self.actor.horizontal.position());
            let base = axis.position() as f32;
            *axis = PixelAxis::from_snapshot(axis.position(), (base + axis.remainder()) - base)?;
        }
        let y = axis.position().saturating_add(1).min(handoff.target_y);
        if y == handoff.target_y {
            self.actor.horizontal_speed = self.actor.horizontal_speed.round_ties_even();
            self.actor.vertical.finish_side_transition(handoff.target_y);
        } else {
            *axis = PixelAxis::from_snapshot(y, axis.remainder())?;
        }
        self.previous_jump_held = jump_held;
        handoff.remaining -= 1;
        if handoff.remaining == 0 {
            self.down_handoff = None;
            self.grip.stamina = 110.0;
            self.grip.slide_remaining = 1.2;
            if let Some(control) = &mut self.ordinary_dash {
                control.charged = true;
                control.refill_delay = 0.0;
            }
        } else {
            self.down_handoff = Some(handoff);
        }
        Some(RoomTick {
            motion: LocomotionTick {
                before_move_grounded: false,
                jumped: false,
                blocked_x: false,
                blocked_y: false,
            },
            left_bounds: false,
            side_exit: None,
        })
    }

    fn step_up_handoff(&mut self, mut handoff: UpHandoff, jump_held: bool) -> Option<RoomTick> {
        if handoff.remaining == 40 {
            self.actor.horizontal = PixelAxis::new(self.actor.horizontal.position());
        }
        let axis = &mut self.actor.vertical.axis;
        if axis.position() > handoff.target_y {
            axis.advance(-60.0 * REFERENCE_DT)?;
            if axis.position() <= handoff.target_y {
                *axis = PixelAxis::new(handoff.target_y);
            }
        } else {
            *axis = PixelAxis::new(handoff.target_y);
        }
        self.previous_jump_held = jump_held;
        handoff.remaining -= 1;
        if handoff.remaining == 0 {
            self.up_handoff = None;
            self.automatic_jump = true;
            self.grip.stamina = 110.0;
            self.grip.slide_remaining = 1.2;
            if let Some(control) = &mut self.ordinary_dash {
                control.charged = true;
                control.refill_delay = 0.0;
            }
        } else {
            self.up_handoff = Some(handoff);
        }
        Some(RoomTick {
            motion: LocomotionTick {
                before_move_grounded: false,
                jumped: false,
                blocked_x: false,
                blocked_y: false,
            },
            left_bounds: false,
            side_exit: None,
        })
    }

    fn fall_checkpoint_at(&self, x: i32) -> Option<FallCheckpoint> {
        if !(self.bounds.left..self.bounds.right).contains(&x) {
            return None;
        }
        if self.fall_checkpoint.is_some() {
            return self.fall_checkpoint;
        }
        self.ordinary_dash?;
        let spawn = self.spike_checkpoint.as_ref()?.spawn;
        let bottom = self.bounds.runtime_bottom()?;
        // A lower neighbor may own the downward transition. Do not treat
        // unsupported downward handoffs as a pit.
        if self.neighbors.iter().any(|(_, b)| {
            (b.left..b.right).contains(&x)
                && b.top >= bottom
                && i64::from(b.top) - i64::from(bottom) <= 16
        }) {
            return None;
        }
        Some(FallCheckpoint {
            spawn,
            maximum_top: bottom.checked_add(4)?,
        })
    }

    fn in_bounds(&self) -> bool {
        let x = self.actor.horizontal.position();
        let y = self.actor.vertical.axis.position();
        self.bounds.contains(x, y)
            || (self.ordinary_dash.is_some()
                && !self.down_transition_disabled
                && y == self.bounds.bottom
                && (self.bounds.left..self.bounds.right).contains(&x)
                && self.side_neighbor(SideExit::Down).is_some())
            || self
                .fall_checkpoint_at(x)
                .is_some_and(|p| y >= self.bounds.bottom && !p.passed(y, self.collider_height()))
    }
}
