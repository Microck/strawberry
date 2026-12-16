//! Runtime for one authored room, with explicit checkpoints and exit boundaries.
pub use crate::{ridge_breath::BreathView, ridge_gondola::GondolaPhase};

use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
};

use crate::{
    booster::GreenBooster,
    bridge::BridgeEvent,
    climb::{AttachedClimb, ClimbContact, ClimbMotion},
    cloud::{self, Cloud},
    crumble::CrumbleBlock,
    dash::OrdinaryDash,
    dream_path::DreamPath,
    dust_spinner::DustSpinner,
    falling::FallingBlock,
    locomotion::{CollisionProbe, LocomotionTick, NormalLocomotion, NormalPosture},
    map::{Map, Node, Value},
    movement::{linux_140_horizontal_speed, Direction, PixelAxis, RunContext},
    phone_scene::PhoneScene,
    pursuit::{Pursuit, TrailPose},
    refill::DashRefill,
    resort_clutter::{
        ClutterBlock, ClutterButton, ClutterGate, ClutterMeeting, ClutterPress, SinkingShelf,
    },
    resort_lobby::{Hallway, Lobby, Suite},
    resort_pursuit::{self, Contact as RooftopContact, RooftopPursuit},
    resort_roof::{RooftopEndingRun, RooftopIntro},
    ridge_gate::RidgeGate,
    ridge_gondola::GondolaScene,
    ridge_mover::RidgeMover,
    room_collision::{coord, BridgeSimulation, DashBlock, DreamRect, RoomCollision, SolidRect},
    room_lock::{self, KeyInventory, RoomLock},
    spikes::{SpikeField, TriggerStrip},
    spring::{wall_spring, SpringSet},
    story::{self, BridgeRescue, BridgeTutorialDash, Encounter, ScriptedWalk, WalkTarget},
    swap_block::SwapBlock,
    switch_gate::SwitchGate,
    terrain::{RoomTerrain, TerrainError},
    travel_platform::TravelPlatform,
    vertical::{JumpInput, NormalVertical},
    wind::Wind,
    zip_mover::{self, ZipLift, ZipMotor, ZipTrack},
};
pub use crate::{
    phone_scene::PhoneKind,
    resort_clutter::ClutterColor,
    resort_lobby::{LobbyPhase, LobbyVisual},
};

#[path = "room_booster.rs"]
mod room_booster;
pub use room_booster::{TempleBFirstRedDash, TempleBFirstRedPhase, TempleBFirstRedStatus};
#[path = "room_epilogue_intro.rs"]
mod room_epilogue_intro;
#[path = "room_farewell_intro.rs"]
mod room_farewell_intro;
#[path = "room_old_site_heart.rs"]
mod room_old_site_heart;
pub use room_old_site_heart::OldSiteCueTicket;
#[path = "room_ordinary_dash.rs"]
mod room_ordinary_dash;
#[path = "room_reflection_swim.rs"]
mod room_reflection_swim;
#[path = "room_summit_passage.rs"]
mod room_summit_passage;
pub use room_summit_passage::SummitPassage;
#[path = "room_swap.rs"]
mod room_swap;
#[path = "room_temple_crystal.rs"]
mod room_temple_crystal;
#[path = "room_temple_gate.rs"]
mod room_temple_gate;
#[path = "room_temple_phone.rs"]
mod room_temple_phone;
#[path = "room_temple_theo.rs"]
mod room_temple_theo;
#[path = "room_transitions.rs"]
mod room_transitions;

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

/// Independent ordinary and crouch-dash buttons sharing one dash charge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DashButtons {
    pub ordinary: DashInput,
    pub crouch: DashInput,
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
struct WallBoost {
    away: Direction,
    remaining: f32,
    sampled_away: bool,
}

#[derive(Clone, Copy)]
struct WallRetention {
    speed: f32,
    remaining: f32,
    retry_after_clip: bool,
}

impl WallRetention {
    fn new(speed: f32, retry_after_clip: bool) -> Self {
        Self {
            speed,
            remaining: 0.06,
            retry_after_clip,
        }
    }

    fn aged(self, dt: f32) -> Option<Self> {
        (self.remaining > dt).then_some(Self {
            remaining: self.remaining - dt,
            ..self
        })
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
    wall_retention: Option<WallRetention>,
    returning_swap_rise: bool,
    wall_boost: Option<WallBoost>,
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
            returning_swap_rise: false,
            wall_boost: None,
            crouched: false,
            slide_remaining: 1.2,
            was_sliding: false,
        }
    }
}

impl GripState {
    fn advance_wall_boost(&mut self, actor: &mut NormalLocomotion, input: Direction, dt: f32) {
        let Some(mut boost) = self.wall_boost.take() else {
            return;
        };
        // The boost observes the preceding update's horizontal input.
        if boost.sampled_away {
            actor.horizontal_speed = if boost.away == Direction::Left {
                -130.0
            } else {
                130.0
            };
            self.stamina += 27.5;
        } else {
            boost.remaining -= dt;
            let direction = if self.forced_move > 0.0 {
                self.forced_direction
            } else {
                input
            };
            boost.sampled_away = direction == boost.away;
            self.wall_boost = (boost.remaining > 0.0).then_some(boost);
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
struct BadelineIntro {
    anchor: [i32; 2],
    age: Option<u16>,
    cues: u16,
    reveal_age: Option<u16>,
    laughing: bool,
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
enum FallLimit {
    ActorTop(i32),
    Feet(i32),
}

#[derive(Clone, Copy)]
struct FallCheckpoint {
    spawn: [i32; 2],
    limit: FallLimit,
}

impl FallCheckpoint {
    fn passed(self, feet: i32, height: i32) -> bool {
        match self.limit {
            FallLimit::ActorTop(y) => i64::from(feet) - i64::from(height) > i64::from(y),
            FallLimit::Feet(y) => feet > y,
        }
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
    buffered_crouch: bool,
    resort_down_attack: f32,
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
            buffered_crouch: false,
            resort_down_attack: 0.0,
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

struct PendingLateralRetry {
    feet: [i32; 2],
    height: i32,
    starts: Vec<[i32; 2]>,
    targets: Vec<(SolidRect, [i32; 2])>,
    point: SpikeCheckpoint,
}

struct SpikeCheckpoint {
    // A lateral arrival owns only the next spike retry.
    lateral_spawn: Option<[i32; 2]>,
    spawn: [i32; 2],
    field: SpikeField,
    redirects: Vec<SpawnRedirect>,
}

struct SpawnRedirect {
    rect: SolidRect,
    spawn: [i32; 2],
    inside: bool,
}

#[path = "old_site_registration.rs"]
pub mod old_site_registration;

#[path = "ridge_npc.rs"]
mod ridge_npc;
pub use ridge_npc::{RidgeContinuationOwner, RidgeGuideStep};

#[path = "core_runtime_session.rs"]
pub mod core_runtime_session;

pub struct RoomRun {
    pub name: String,
    temple_depths_b01: bool,
    temple_depths_b07: bool,
    temple_depths_b09: bool,
    temple_b19_rims: [Option<(i32, i32, f32)>; 5],
    temple_b19_hanger: Option<(i32, i32)>,
    pub bounds: Bounds,
    pub collision: RoomCollision,
    pub actor: NormalLocomotion,
    entry: [f32; 2],
    previous_jump_held: bool,
    jump_buffer: Option<f32>,
    bridge_simulation: Option<BridgeSimulation>,
    lifecycle_enabled: bool,
    fall_checkpoint: Option<FallCheckpoint>,
    farewell_intro: Option<room_farewell_intro::Opening>,
    farewell_inlet_pit: bool,
    spike_checkpoint: Option<SpikeCheckpoint>,
    pending_lateral_retry: Option<PendingLateralRetry>,
    recovery: Recovery,
    grip: GripState,
    encounter: Option<Encounter>,
    bridge_rescue: Option<BridgeRescue>,
    bridge_dash: Option<BridgeTutorialDash>,
    ordinary_dash: Option<DashControl>,
    old_site_heart_cue: Option<room_old_site_heart::ContactProbe>,
    old_site_registration: Option<old_site_registration::Producer>,
    reflection_swim: Option<room_reflection_swim::Swim>,
    broken_dash_blocks: BTreeMap<String, BTreeSet<i32>>,
    up_handoff: Option<UpHandoff>,
    down_handoff: Option<DownHandoff>,
    down_transition_disabled: bool,
    dream_mirror: Option<DreamMirror>,
    old_site_story: bool,
    phone_scene: Option<PhoneScene>,
    resort_locks: Option<room_lock::RoomLockState>,
    dead_end_down_portals: Vec<SolidRect>,
    dust_spinners: Vec<DustSpinner>,
    resort_c_preview_dust: bool,
    resort_c_first_shelf: bool,
    dust_death: bool,
    temple_crystals: Vec<room_temple_crystal::TempleCrystal>,
    temple_crystal_death: bool,
    rooftop_death: bool,
    lobby: Option<Lobby>,
    lobby_completed: bool,
    resort_hallway: Option<Hallway>,
    resort_hallway_completed: u8,
    resort_clutter: Vec<ClutterBlock>,
    resort_shelves: Vec<SinkingShelf>,
    resort_triggers: Vec<TriggerStrip>,
    clouds: Vec<Cloud>,
    ridge_gates: Vec<RidgeGate>,
    gondola: Option<GondolaScene>,
    ridge_camera: Option<ridge_npc::RidgeCameraPreview>,
    mirror_entrance: Option<usize>,
    mirror_phone: Option<room_temple_phone::TemplePhone>,
    mirror_phone_done: bool,
    mirror_theo: Option<room_temple_theo::TheoMirror>,
    mirror_theo_story: bool,
    mirror_theo_done: bool,
    temple_badeline_intro: Option<room_temple_theo::TempleBadelineIntro>,
    temple_badeline_intro_done: bool,
    ridge_movers: Vec<RidgeMover>,
    swap_blocks: Vec<SwapBlock>,
    boosters: Vec<GreenBooster>,
    boost_hold: Option<usize>,
    red_boosters: Vec<room_booster::RedBooster>,
    active_red_booster: Option<usize>,
    carried_red_booster: Option<room_booster::RedPhase>,
    temple_c10_gate: Option<room_temple_gate::TempleC10Gate>,
    temple_gate: Option<room_temple_gate::TemplePassage>,
    temple_behind_gate: Option<room_temple_gate::TempleBehindGate>,
    temple_b16_floor_switches: [Option<room_temple_gate::TempleFloorButton>; 2],
    temple_b16_curtain: Option<room_temple_gate::TempleMirrorCurtain>,
    temple_void: Option<room_temple_gate::TempleVoid>,
    temple_void_wake_age: Option<u8>,
    temple_c01_departure: bool,
    old_site_awake_departure: bool,
    temple_descent: Option<room_temple_gate::TempleDescent>,
    temple_ceiling: Option<room_temple_gate::CeilingPassages>,
    temple_ceiling_pressed: [bool; 4],
    temple_switch_pressed: bool,
    temple_floor_pressed: [bool; 2],
    boost_auto_pause: bool,
    travel_platforms: Vec<TravelPlatform>,
    wind: Wind,
    resort_buttons: Vec<ClutterButton>,
    clutter_press: Option<ClutterPress>,
    resort_clutter_gates: Vec<ClutterGate>,
    resort_clutter_meeting: Option<ClutterMeeting>,
    resort_suite: Option<Suite>,
    resort_suite_completed: bool,
    resort_rooftop: Option<RooftopIntro>,
    resort_rooftop_done: bool,
    rooftop_ending_run: Option<RooftopEndingRun>,
    rooftop_pursuit: Option<RooftopPursuit>,
    resort_clutter_open: bool,
    resort_clutter_talks: u8,
    clutter_cleared: u8,
    switch_gate: Option<SwitchGate>,
    badeline_intro: Option<BadelineIntro>,
    badeline_intro_seen: bool,
    badeline_pursuit: Option<Pursuit>,
    badeline_death: bool,
    dream_paths: Vec<Option<DreamPath>>,
    dream_paths_started: bool,
    timed_side_handoffs: bool,
    horizontal_handoff: Option<HorizontalHandoff>,
    core_a_onward_closed: bool,
    core_preview_session: Option<Box<core_runtime_session::Binding>>,
    automatic_jump: bool,
    floor_springs: Option<SpringSet>,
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
    city_3b_cap: bool,
    old_site_wake: Option<u8>,
    epilogue_intro: Option<room_epilogue_intro::EpilogueIntro>,
    epilogue_cabin: Option<room_epilogue_intro::CabinDoor>,
    neighbors: Vec<(String, Bounds)>,
    ended: bool,
}

pub(crate) fn carry_solid_rider(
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

// Bounds misses keep their slots; malformed lists are rejected.
fn authored_spawns(room: &Node<'_>, b: Bounds) -> Option<Vec<Option<[i32; 2]>>> {
    room.children
        .iter()
        .filter(|n| n.name == "entities")
        .flat_map(|n| &n.children)
        .filter(|n| n.name == "player")
        .map(|n| {
            let x = b.left.checked_add(coord(n, "x")?)?;
            let y = b.top.checked_add(coord(n, "y")?)?;
            Some(b.contains(x, y).then_some([x, y]))
        })
        .collect()
}

fn authored_spawn(room: &Node<'_>, bounds: Bounds) -> Option<[i32; 2]> {
    match authored_spawns(room, bounds)?.as_slice() {
        [one] => *one,
        _ => None,
    }
}

fn nearest_spawn(room: &Node<'_>, bounds: Bounds, [x, y]: [f32; 2]) -> Option<[i32; 2]> {
    authored_spawns(room, bounds)?
        .into_iter()
        .flatten()
        .min_by(|a, b| {
            let d = |[i, j]: [i32; 2]| {
                let (dx, dy) = (i as f32 - x, j as f32 - y);
                dx * dx + dy * dy
            };
            d(*a).total_cmp(&d(*b))
        })
}

impl RoomRun {
    /// Resolve an authored ordinal only when all authored spawns are valid.
    pub fn spawn_at(map: &Map<'_>, name: &str, index: usize) -> Result<[i32; 2], TerrainError> {
        let room = Self::find_room(map, name)?;
        authored_spawns(room, room_bounds(room)?)
            .filter(|spawns| spawns.iter().all(Option::is_some))
            .and_then(|spawns| spawns.get(index).copied().flatten())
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

    /// Load the standalone Core A entrance with its decoded closed gate.
    /// No inventory source, opening clock, transition or default enablement.
    pub fn load_core_closed_unknown(
        map: &Map<'_>,
        name: &str,
        actor: NormalLocomotion,
    ) -> Result<Self, TerrainError> {
        let gate = crate::core_heart_gate::CoreGateRoom::from_map(map, name, None)
            .ok_or(TerrainError("missing scoped closed Core gate"))?;
        let mut run = Self::load(map, name, actor)?;
        run.collision
            .bind_core_closed_slabs(gate.slabs(), [run.bounds.left, run.bounds.top])?;
        Ok(run)
    }

    /// Mount the static, unknown-inventory gate on a timed Core A arrival.
    /// The caller still owns the earned actor and its room handoff.
    pub fn mount_core_a_onward_closed_preview(
        &mut self,
        map: &Map<'_>,
    ) -> Result<(), TerrainError> {
        if self.horizontal_handoff.is_none() {
            return Err(TerrainError(
                "closed Core A preview requires a timed arrival",
            ));
        }
        self.bind_core_a_onward_closed(map)
    }

    fn bind_core_a_onward_closed(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        const BAD: TerrainError = TerrainError("unsupported closed Core A receiving gate");
        if self.core_a_onward_closed || self.core_closed_gate_rectangles().next().is_some() {
            return Err(BAD);
        }
        let slabs = crate::core_heart_gate::CoreGateRoom::from_map(map, &self.name, None)
            .ok_or(BAD)?
            .slabs();
        if room_bounds(Self::find_room(map, &self.name)?)? != self.bounds
            || i64::from(self.actor.horizontal.position()) + 4 > i64::from(slabs.upper[0])
        {
            return Err(BAD);
        }
        self.collision
            .bind_core_closed_slabs(slabs, [self.bounds.left, self.bounds.top])?;
        self.core_a_onward_closed = true;
        Ok(())
    }

    /// Mount qualified joined slabs only in the explicit receiving preview.
    /// No inventory, session state, reset side effect or ordinary route capability.
    pub fn mount_core_b_closed_preview(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        let bad = TerrainError(crate::core_b_closed_preview::ERROR);
        if self.name != "lvl_01" || self.core_closed_gate_rectangles().next().is_some() {
            return Err(bad);
        }
        let slabs = crate::core_b_closed_preview::geometry(map).ok_or(bad)?;
        self.collision
            .bind_core_closed_slabs(slabs, [self.bounds.left, self.bounds.top])
    }

    /// The closed preview must never progress east of the attached west face.
    pub fn core_b_closed_preview_stays_west(&self) -> bool {
        let mut slabs = self.core_closed_gate_rectangles();
        let bound = i64::from(self.actor.horizontal.position()) + 4;
        matches!( (slabs.next(),slabs.next(),slabs.next()),
            (Some(up),Some(down),None)
            if up[0] == down[0] && up[3] == down[1] && bound <= up[0])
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
        let mut collision = RoomCollision::from_room(room)?;
        collision.register_reflection_crush(map.name, name, room)?;
        let temple_b19_rims = if (map.name, name) == ("5-MirrorTemple", "lvl_b-19") {
            [
                ("spikesUp", 360, 45, 356, 0.25),
                ("spinner", 744, 92, 732, 0.25),
                ("spikesUp", 912, 114, 908, 0.103_1),
                ("spikesUp", 1144, 143, 1140, 0.25),
                ("spikesUp", 1304, 163, 1300, 0.25),
            ]
            .map(|(kind, entity_x, tile_x, face_x, remainder)| {
                room.children
                    .iter()
                    .filter(|node| node.name == "entities")
                    .flat_map(|group| &group.children)
                    .find(|node| {
                        node.name == kind
                            && coord(node, "x") == Some(entity_x)
                            && coord(node, "y") == Some(80)
                            && (kind != "spikesUp" || coord(node, "width") == Some(8))
                            && collision.terrain.tile_is_solid(tile_x, 10)
                    })
                    .and_then(|_| {
                        Some((
                            bounds.left.checked_add(face_x)?,
                            bounds.top.checked_add(87)?,
                            remainder,
                        ))
                    })
            })
        } else {
            [None; 5]
        };
        // The hanger ends at row 16.
        let temple_b19_hanger = (map.name == "5-MirrorTemple"
            && name == "lvl_b-19"
            && [108, 109].into_iter().all(|tile| {
                collision.terrain.tile_is_solid(tile, 15)
                    && !collision.terrain.tile_is_solid(tile, 16)
            }))
        .then(|| Some((bounds.left.checked_add(860)?, bounds.top.checked_add(128)?)))
        .flatten();
        let temple_c10_gate = if (map.name, name) == ("5-MirrorTemple", "lvl_c-10") {
            room_temple_gate::TempleC10Gate::load(
                room,
                bounds.right.saturating_sub(bounds.left),
                bounds.bottom.saturating_sub(bounds.top),
            )
        } else {
            None
        };
        let temple_gate = match (map.name, name) {
            ("5-MirrorTemple", "lvl_a-00") => room_temple_gate::TemplePassage::load(room)?,
            ("5-MirrorTemple", "lvl_b-09") => room_temple_gate::TemplePassage::load_b09(room),
            ("5-MirrorTemple", "lvl_a-08" | "lvl_b-00") => {
                room_temple_gate::TemplePassage::load_floor(room)?
            }
            _ => None,
        };
        let temple_behind_gate = if map.name == "5-MirrorTemple"
            && matches!(
                name,
                "lvl_a-01" | "lvl_b-00" | "lvl_b-01" | "lvl_b-02" | "lvl_c-08b"
            ) {
            room_temple_gate::TempleBehindGate::load(room)?
        } else {
            None
        };
        let temple_ceiling = if map.name == "5-MirrorTemple"
            && matches!(
                name,
                "lvl_a-05" | "lvl_b-11" | "lvl_b-13" | "lvl_c-01b" | "lvl_c-08b"
            ) {
            room_temple_gate::CeilingPassages::load(room, name)?
        } else {
            None
        };
        if let Some(gate) = &temple_gate {
            let solids = if name == "lvl_b-09" {
                gate.b09_solids()
            } else {
                gate.solids()
            };
            collision.temple_passage_solids[..2].copy_from_slice(&solids);
        } else if map.name == "5-MirrorTemple" && name == "lvl_b-09" {
            collision.temple_passage_solids[room_temple_gate::B09_CLOSED_GATE_SLOT] =
                room_temple_gate::load_b09_closed_gate(room);
        }
        if let Some(gates) = &temple_ceiling {
            collision.temple_passage_solids = gates.solids();
        }
        if let Some(gate) = &temple_c10_gate {
            collision.temple_passage_solids[0] = gate.solid();
        }
        let temple_b16_floor_switches = if map.name == "5-MirrorTemple" && name == "lvl_b-16" {
            [32, 272].map(|x| room_temple_gate::TempleFloorButton::load_b16(room, x))
        } else {
            [const { None }; 2]
        };
        for (slot, switch) in temple_b16_floor_switches.iter().enumerate() {
            if let Some(switch) = switch {
                collision.temple_passage_solids[slot] = Some(switch.marker());
            }
        }
        let temple_b16_curtain = if map.name == "5-MirrorTemple" && name == "lvl_b-16" {
            room_temple_gate::TempleMirrorCurtain::load_b16(room)
        } else {
            None
        };
        let cloud_lift_origin =
            cloud::farewell_lift_origin(map.name, name, [bounds.left, bounds.top]);
        let clouds = collision.load_clouds(room, cloud_lift_origin)?;
        let travel_platforms = collision.load_travel_platforms(room)?;
        let wind = Wind::from_room(room)?;
        let entry_hitbox = actor
            .horizontal
            .position()
            .checked_sub(bounds.left)
            .zip(actor.vertical.axis.position().checked_sub(bounds.top))
            .and_then(|(x, y)| {
                Some(SolidRect {
                    left: x.checked_sub(4)?,
                    top: y.checked_sub(11)?,
                    right: x.checked_add(4)?,
                    bottom: y,
                })
            });
        let ridge_gates = RidgeGate::load(room, entry_hitbox)?;
        collision.ridge_solids = ridge_gates.iter().map(|gate| gate.solid()).collect();
        let ridge_movers = RidgeMover::load(room)?;
        collision.ridge_mover_solids = ridge_movers.iter().map(|m| m.solid()).collect();
        let swap_blocks = if map.name == "5-MirrorTemple" {
            SwapBlock::load(room)?
        } else {
            Vec::new()
        };
        collision.swap_solids = swap_blocks
            .iter()
            .map(|block| Some(block.solid()))
            .collect();
        let switch_gate = if map.name == "4-GoldenRidge" && name == "lvl_c-09" {
            SwitchGate::load(room)?
        } else {
            None
        };
        collision.switch_solid = switch_gate.as_ref().map(SwitchGate::solid);
        let gondola = if map.name == "4-GoldenRidge" && name == "lvl_d-10" {
            GondolaScene::load(room, bounds.left)?
        } else {
            None
        };
        collision.gondola_solid = gondola.map(GondolaScene::floor);
        let resort_locks = (map.name == "5-MirrorTemple")
            .then(|| room_lock::temple_locks(room, name, KeyInventory::default(), &mut collision))
            .transpose()?;
        Ok(Self {
            name: name.to_owned(),
            temple_depths_b01: map.name == "5-MirrorTemple" && name == "lvl_b-01",
            temple_depths_b07: map.name == "5-MirrorTemple" && name == "lvl_b-07",
            temple_depths_b09: map.name == "5-MirrorTemple" && name == "lvl_b-09",
            temple_b19_rims,
            temple_b19_hanger,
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
            farewell_intro: None,
            farewell_inlet_pit: map.name == "LostLevels" && name == "lvl_intro-02-launch",
            spike_checkpoint: None,
            pending_lateral_retry: None,
            recovery: Recovery::Active,
            grip: GripState::default(),
            encounter: Encounter::load(room, bounds.left, bounds.top),
            bridge_rescue: BridgeRescue::load(room, bounds.left, bounds.top),
            bridge_dash: None,
            ordinary_dash: None,
            old_site_heart_cue: None,
            old_site_registration: None,
            reflection_swim: None,
            broken_dash_blocks: BTreeMap::new(),
            up_handoff: None,
            down_handoff: None,
            dream_mirror: None,
            old_site_story: false,
            phone_scene: None,
            resort_locks,
            dead_end_down_portals: Vec::new(),
            dust_spinners: Vec::new(),
            resort_c_preview_dust: false,
            resort_c_first_shelf: false,
            dust_death: false,
            rooftop_death: false,
            lobby: None,
            lobby_completed: false,
            resort_hallway: None,
            resort_hallway_completed: 0,
            resort_clutter: Vec::new(),
            resort_shelves: Vec::new(),
            resort_triggers: Vec::new(),
            clouds,
            ridge_gates,
            gondola,
            ridge_camera: None,
            mirror_entrance: None,
            mirror_phone: if map.name == "5-MirrorTemple" && name == "lvl_a-00c" {
                room_temple_phone::TemplePhone::load(room)?
            } else {
                None
            },
            mirror_phone_done: false,
            mirror_theo: room_temple_theo::TheoMirror::load(map.name, name, room)?,
            mirror_theo_story: false,
            mirror_theo_done: false,
            temple_badeline_intro_done: false,
            temple_badeline_intro: room_temple_theo::TempleBadelineIntro::load(
                map.name, name, room,
            )?,
            ridge_movers,
            temple_crystals: room_temple_crystal::TempleCrystal::load(
                map.name,
                name,
                room,
                &swap_blocks,
            )?,
            temple_crystal_death: false,
            swap_blocks,
            boosters: GreenBooster::load(room)?,
            boost_hold: None,
            red_boosters: if map.name == "5-MirrorTemple"
                && matches!(
                    name,
                    "lvl_a-00"
                        | "lvl_a-01"
                        | "lvl_a-03"
                        | "lvl_a-05"
                        | "lvl_a-08"
                        | "lvl_a-12"
                        | "lvl_b-02"
                        | "lvl_b-03"
                        | "lvl_b-06"
                        | "lvl_b-09"
                        | "lvl_b-16"
                        | "lvl_b-19"
                        | "lvl_c-01b"
                        | "lvl_c-01c"
                ) {
                room_booster::RedBooster::load(room, name)?
            } else {
                Vec::new()
            },
            active_red_booster: None,
            carried_red_booster: None,
            boost_auto_pause: false,
            temple_c10_gate,
            temple_gate,
            temple_behind_gate,
            temple_b16_floor_switches,
            temple_b16_curtain,
            temple_void: None,
            temple_void_wake_age: None,
            temple_c01_departure: false,
            old_site_awake_departure: false,
            temple_descent: None,
            temple_ceiling,
            temple_ceiling_pressed: [false; 4],
            temple_switch_pressed: false,
            temple_floor_pressed: [false; 2],
            travel_platforms,
            wind,
            resort_buttons: Vec::new(),
            clutter_press: None,
            resort_clutter_gates: Vec::new(),
            resort_clutter_meeting: None,
            resort_suite: None,
            resort_suite_completed: false,
            resort_rooftop: None,
            resort_rooftop_done: false,
            rooftop_ending_run: None,
            rooftop_pursuit: None,
            resort_clutter_open: false,
            resort_clutter_talks: 0,
            clutter_cleared: 0,
            switch_gate,
            badeline_intro: None,
            badeline_intro_seen: false,
            badeline_pursuit: None,
            badeline_death: false,
            dream_paths: Vec::new(),
            dream_paths_started: false,
            down_transition_disabled: room.attributes.iter().any(|(key, value)| {
                *key == "disableDownTransition" && matches!(value, Value::Bool(true))
            }),
            timed_side_handoffs: false,
            horizontal_handoff: None,
            core_a_onward_closed: false,
            core_preview_session: None,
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
            city_3b_cap: (map.name, name) == ("1-ForsakenCity", "lvl_3b"),
            old_site_wake: None,
            epilogue_intro: None,
            epilogue_cabin: if (map.name, name) == ("8-Epilogue", "lvl_outside") {
                room_epilogue_intro::CabinDoor::load(room, bounds)?
            } else {
                None
            },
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

    pub fn gondola_phase(&self) -> GondolaPhase {
        self.gondola
            .map_or_else(GondolaPhase::default, GondolaScene::phase)
    }

    pub fn gondola_floor_marker(&self) -> Option<[i64; 4]> {
        self.collision.gondola_solid.map(|body| {
            let [x, y] = [i64::from(self.bounds.left), i64::from(self.bounds.top)];
            [
                x + i64::from(body.left),
                y + i64::from(body.top),
                x + i64::from(body.right),
                y + i64::from(body.bottom),
            ]
        })
    }

    pub fn gondola_facing(&self) -> Option<Direction> {
        if self.ridge_first_child_facing() {
            return Some(Direction::Left);
        }
        self.gondola.and_then(GondolaScene::facing).map(|facing| {
            if facing > 0 {
                Direction::Right
            } else {
                Direction::Left
            }
        })
    }

    pub fn gondola_breath_view(&self) -> Option<BreathView> {
        self.gondola.and_then(GondolaScene::breath_view)
    }

    /// Deliver the next pending Golden Ridge preview cue.
    pub fn gondola_cue(&mut self) -> bool {
        let origin = [self.bounds.left, self.bounds.top];
        self.gondola
            .as_mut()
            .is_some_and(|scene| scene.cue(self.actor, origin, REFERENCE_DT))
    }

    fn step_gondola(&mut self, input: RoomInput) -> Option<RoomTick> {
        let scene = self.gondola.as_mut()?;
        let mut actor = self.actor;
        if scene.ride_locked() {
            scene.advance_ride(
                &mut actor,
                [self.bounds.left, self.bounds.top],
                input.jump_held,
                REFERENCE_DT,
            )?;
            self.collision.gondola_solid = Some(scene.floor());
            self.actor = actor;
            return Some(RoomTick {
                motion: LocomotionTick {
                    before_move_grounded: true,
                    jumped: false,
                    blocked_x: false,
                    blocked_y: false,
                },
                left_bounds: false,
                side_exit: None,
            });
        }
        let blocks = |probe, x: i32, y: i32| {
            x.checked_sub(self.bounds.left)
                .zip(y.checked_sub(self.bounds.top))
                .is_none_or(|(x, y)| self.collision.blocks_posture(probe, x, y, false))
        };
        let grounded = actor
            .vertical
            .is_grounded(|y| blocks(CollisionProbe::Ground, actor.horizontal.position(), y))?;
        let before = actor;
        scene.prepare(&mut actor, REFERENCE_DT);
        story::settle(&mut actor, grounded, true, REFERENCE_DT);
        let (blocked_x, blocked_y) = actor.integrate_velocity(REFERENCE_DT, blocks)?;
        let settled = if scene.facing().is_some() && grounded {
            actor
                .vertical
                .is_grounded(|y| blocks(CollisionProbe::Ground, actor.horizontal.position(), y))?
        } else {
            grounded
        };
        scene.after_move(&mut actor, before, settled, REFERENCE_DT);
        if let Some(facing) = scene.facing() {
            self.grip.facing = facing;
        } else if actor.horizontal_speed != 0.0 {
            self.grip.facing = actor.horizontal_speed.signum() as i32;
        }
        self.actor = actor;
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
        let eligible = self.c10_direct_update_eligible();
        let row = self.step_story_motion(input, grip)?;
        self.advance_c10_gate_after_motion(&row, eligible);
        Some(row)
    }

    fn step_story_motion(&mut self, input: RoomInput, grip: GripInput) -> Option<RoomTick> {
        if self.ended || !self.in_bounds() {
            return None;
        }
        if self.story_completed || !self.encounter.is_some_and(Encounter::locked) {
            let tick = self.step_grip_motion(input, grip)?;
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
            self.fall_checkpoint = Some(FallCheckpoint {
                spawn,
                limit: FallLimit::ActorTop(maximum_top),
            });
        }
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
                let [target_x, target_y] = redirect.spawn;
                // A retry starts standing. A clear midpoint is not enough:
                // the hull can overlap a solid at either shoulder or a spike.
                let free = target_x
                    .checked_sub(self.bounds.left)
                    .zip(target_y.checked_sub(self.bounds.top))
                    .is_some_and(|(x, y)| {
                        !self
                            .collision
                            .blocks_standing(CollisionProbe::Horizontal, x, y)
                    });
                let neutral_actor = NormalLocomotion {
                    horizontal: PixelAxis::new(target_x),
                    horizontal_speed: 0.0,
                    vertical: NormalVertical::new(PixelAxis::new(target_y), 0.0),
                };
                if free && !point.field.touches(neutral_actor, false) {
                    point.spawn = redirect.spawn;
                    if point.lateral_spawn.is_some() {
                        point.lateral_spawn = Some(redirect.spawn);
                    }
                }
            }
            redirect.inside = inside;
        }
    }

    /// The ordinary authored retry point, also used by the Summit crystal.
    /// A preview-only lateral selection is handled only by spike contact.
    pub fn spike_respawn_point(&self) -> Option<[i32; 2]> {
        self.spike_checkpoint.as_ref().map(|p| p.spawn)
    }

    /// Mount the bounded C preview without starting Resort A's story or inventory.
    pub fn mount_resort_c_preview_dust(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        const BAD: TerrainError = TerrainError("unsupported Resort C dust preview entry");
        match self.name.as_str() {
            "lvl_00" => {
                if Self::spawn_at(map, &self.name, 0).ok()
                    != Some([
                        self.actor.horizontal.position(),
                        self.actor.vertical.axis.position(),
                    ])
                    || self.actor.horizontal_speed != 0.0
                    || self.actor.vertical.speed != 0.0
                {
                    return Err(BAD);
                }
            }
            "lvl_01" if self.up_handoff.is_some() => {}
            _ => return Err(BAD),
        }
        self.load_resort_c_preview_dust(map)
    }

    fn load_resort_c_preview_dust(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        const BAD: TerrainError = TerrainError("unsupported Resort C dust preview");
        if map.name != "3X-CelestialResort"
            || !matches!(self.name.as_str(), "lvl_00" | "lvl_01")
            || self.ordinary_dash.is_none()
            || self.resort_c_preview_dust
            || self.resort_locks.is_some()
            || !self.dust_spinners.is_empty()
        {
            return Err(BAD);
        }
        if self.name == "lvl_00" {
            let mut north = self.neighbors.iter().filter(|(_, b)| {
                b.bottom == self.bounds.top
                    && b.left < self.bounds.right
                    && self.bounds.left < b.right
            });
            let (_, receiver) = north
                .next()
                .filter(|(name, _)| name == "lvl_01")
                .ok_or(BAD)?;
            let x0 = self
                .bounds
                .left
                .max(receiver.left)
                .checked_add(4)
                .ok_or(BAD)?;
            let x1 = self
                .bounds
                .right
                .min(receiver.right)
                .checked_sub(4)
                .ok_or(BAD)?;
            if north.next().is_some()
                || !(x0..=x1).any(|x| {
                    let local = x - self.bounds.left;
                    !self.collision.terrain.overlaps(local - 4, 0, local + 4, 1)
                })
            {
                return Err(BAD);
            }
        }
        let room = Self::find_room(map, &self.name)?;
        let dust = DustSpinner::from_room(room, [self.bounds.left, self.bounds.top])?;
        self.dust_spinners = dust;
        self.resort_c_preview_dust = true;
        Ok(())
    }

    /// Mount the preview's first shelf only on the earned Resort C north handoff.
    pub fn mount_resort_c_first_shelf(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        if self.up_handoff.is_none() {
            return Err(TerrainError("missing Resort C north handoff"));
        }
        self.load_resort_c_first_shelf(map)
    }

    fn load_resort_c_first_shelf(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        const BAD: TerrainError = TerrainError("invalid first Resort C sinking shelf owner");
        if !self.resort_c_preview_dust
            || self.resort_c_first_shelf
            || self.resort_locks.is_some()
            || !self.resort_shelves.is_empty()
            || map.name != "3X-CelestialResort"
            || self.name != "lvl_01"
        {
            return Err(BAD);
        }
        let room = Self::find_room(map, &self.name)?;
        if room_bounds(room)? != self.bounds {
            return Err(BAD);
        }
        let mut groups = room.children.iter().filter(|n| n.name == "entities");
        let entities = groups.next().ok_or(BAD)?;
        if groups.next().is_some() {
            return Err(BAD);
        }
        let id = |n: &Node<'_>| {
            n.attributes.iter().filter(|(k, _)| *k == "id").count() == 1
                && coord(n, "id") == Some(24)
        };
        let mut indexed = entities.children.iter().filter(|n| id(n));
        let shelf = indexed.next().ok_or(BAD)?;
        if indexed.next().is_some()
            || shelf.name != "sinkingPlatform"
            || !shelf.children.is_empty()
            || entities
                .children
                .iter()
                .any(|n| n.attributes.iter().filter(|(k, _)| *k == "id").count() > 1)
        {
            return Err(BAD);
        }
        let number = |name| {
            (shelf.attributes.iter().filter(|(k, _)| *k == name).count() == 1)
                .then(|| coord(shelf, name))
                .flatten()
                .ok_or(BAD)
        };
        let span = [number("x")?, number("y")?, number("width")?];
        if span != [88, 64, 32]
            || self.bounds.right.checked_sub(self.bounds.left).ok_or(BAD)? < span[0] + span[2]
            || self.bounds.bottom.checked_sub(self.bounds.top).ok_or(BAD)? <= span[1]
        {
            return Err(BAD);
        }
        for other in entities
            .children
            .iter()
            .filter(|n| n.name == "sinkingPlatform" && !std::ptr::eq(*n, shelf))
        {
            if coord(other, "x").is_none_or(|left| left < span[0] + span[2]) {
                return Err(BAD);
            }
        }
        self.resort_shelves
            .push(self.collision.mount_resort_c_first_shelf(span)?);
        self.resort_c_first_shelf = true;
        Ok(())
    }

    pub fn enable_resort_locks(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        self.load_resort_locks(map, KeyInventory::default())
    }

    fn load_resort_locks(
        &mut self,
        map: &Map<'_>,
        inventory: KeyInventory,
    ) -> Result<(), TerrainError> {
        let room = Self::find_room(map, &self.name)?;
        let (keys, locks) = room_lock::load_locks(room, &self.name, &inventory)?;
        self.dust_spinners = DustSpinner::from_room(room, [self.bounds.left, self.bounds.top])?;
        if matches!(self.name.as_str(), "lvl_08-d" | "lvl_04-d") {
            self.load_lower_seams(map)?;
        }
        if matches!(self.name.as_str(), "lvl_11-x" | "lvl_08-d" | "lvl_roof03") {
            self.switch_gate = SwitchGate::load(room)?;
            self.collision.switch_solid = self.switch_gate.as_ref().map(SwitchGate::solid);
        }
        self.resort_clutter = ClutterBlock::from_room(room)?;
        self.resort_buttons = ClutterButton::from_room(room)?;
        self.resort_clutter_gates = ClutterGate::from_room(room)?;
        if self.name == "lvl_00-d" && !self.resort_suite_completed {
            self.resort_suite = Suite::from_room(room, [self.bounds.left, self.bounds.top])?;
        }
        if self.name == "lvl_roof00" && !self.resort_rooftop_done {
            self.resort_rooftop =
                RooftopIntro::from_room(room, [self.bounds.left, self.bounds.top])?;
        }
        if self.name == "lvl_roof07" {
            self.rooftop_ending_run = RooftopEndingRun::from_room(room, self.bounds.left)?;
        }
        self.resort_clutter_meeting = ClutterMeeting::from_room(
            room,
            [self.bounds.left, self.bounds.top],
            self.clutter_cleared,
        )?;
        self.resort_shelves = self
            .collision
            .load_sinking_shelves(room, self.resort_shelves.first().map(|s| s.slot))?;
        self.resort_triggers = TriggerStrip::from_room(room)?;
        self.resort_hallway = Hallway::from_room(
            room,
            [self.bounds.left, self.bounds.top],
            self.resort_hallway_completed,
        )?;
        self.update_clutter_solids();
        if self.name == "lvl_0x-a" {
            self.lobby = Lobby::from_room(
                room,
                [self.bounds.left, self.bounds.top],
                self.lobby_completed,
            )?;
            self.collision.lobby_solid = self.lobby.and_then(Lobby::solid);
        }

        self.collision.lock_solids = locks
            .iter()
            .map(|lock| (!lock.open).then_some(lock.solid))
            .collect();
        self.resort_locks = Some((inventory, keys, locks));
        Ok(())
    }

    fn load_lower_seams(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        const BAD: TerrainError = TerrainError("invalid adjoining room floor");
        let mut solids = Vec::new();
        for (name, bounds) in self
            .neighbors
            .iter()
            .filter(|(_, b)| b.top == self.bounds.bottom)
        {
            let terrain = RoomTerrain::from_room(Self::find_room(map, name)?)?;
            let limit_left = self.bounds.left.max(bounds.left);
            let limit_right = self.bounds.right.min(bounds.right);
            let top = bounds.top.checked_sub(self.bounds.top).ok_or(BAD)?;
            let bottom = top.checked_add(8).ok_or(BAD)?;
            for col in 0..terrain.dimensions().0 {
                if !terrain.tile_is_solid(col, 0) {
                    continue;
                }
                let tile_left = col
                    .checked_mul(8)
                    .and_then(|x| bounds.left.checked_add(x))
                    .ok_or(BAD)?;
                let left = tile_left.max(limit_left);
                let right = tile_left.checked_add(8).ok_or(BAD)?.min(limit_right);
                if left < right {
                    solids.push(SolidRect {
                        left: left.checked_sub(self.bounds.left).ok_or(BAD)?,
                        right: right.checked_sub(self.bounds.left).ok_or(BAD)?,
                        top,
                        bottom,
                    });
                }
            }
        }
        self.dead_end_down_portals = solids;
        Ok(())
    }

    fn down_portal_blocked(&self) -> bool {
        let x = self
            .actor
            .horizontal
            .position()
            .saturating_sub(self.bounds.left);
        self.dead_end_down_portals
            .iter()
            .any(|r| x.saturating_sub(4) < r.right && x.saturating_add(4) > r.left)
    }

    fn inherit_resort_locks(&self, next: &mut Self, map: &Map<'_>) -> Result<(), TerrainError> {
        if let Some((inventory, _, _)) = &self.resort_locks {
            if map.name == "5-MirrorTemple" {
                if matches!(self.recovery, Recovery::Active) {
                    let room = Self::find_room(map, &next.name)?;
                    next.resort_locks = Some(room_lock::temple_locks(
                        room,
                        &next.name,
                        inventory.clone(),
                        &mut next.collision,
                    )?);
                }
                return Ok(());
            }
            next.lobby_completed = self.lobby_completed;
            next.resort_hallway_completed = self.resort_hallway_completed;
            next.clutter_cleared = self.clutter_cleared;
            next.resort_clutter_open = self.resort_clutter_open;
            next.resort_clutter_talks = self.resort_clutter_talks;
            next.resort_suite_completed = self.resort_suite_completed;
            next.resort_rooftop_done = self.resort_rooftop_done;
            if next.name.starts_with("lvl_roof") && next.name != "lvl_roof07" {
                next.rooftop_pursuit = self.rooftop_pursuit.map(|mut boss| {
                    let camera = resort_pursuit::camera_left(
                        next.actor.horizontal.position(),
                        next.bounds.left,
                        next.bounds.right,
                    );
                    boss.enter_camera(camera);
                    boss
                });
            }
            next.load_resort_locks(map, inventory.clone())?;
        }
        Ok(())
    }

    pub fn resort_lobby_phase(&self) -> Option<LobbyPhase> {
        self.lobby.map(|lobby| lobby.phase)
    }

    pub fn resort_lobby_positions(&self) -> Option<LobbyVisual> {
        if let Some(lobby) = self.lobby {
            return Some(LobbyVisual {
                npc: lobby.npc_position(),
                door: lobby.solid().map(|_| lobby.door_center()),
            });
        }
        if let Some(hall) = self.resort_hallway {
            return Some(LobbyVisual {
                npc: hall.npc_position(),
                door: None,
            });
        }
        if let Some(suite) = self.resort_suite {
            return Some(LobbyVisual {
                npc: Some(suite.npc),
                door: None,
            });
        }
        if let Some(roof) = self.resort_rooftop {
            return Some(LobbyVisual {
                npc: roof.oshiro(),
                door: None,
            });
        }
        self.resort_clutter_meeting.map(|scene| LobbyVisual {
            npc: (self.resort_clutter_talks & 8 == 0).then(|| scene.position()),
            door: None,
        })
    }

    pub fn resort_hallway_phase(&self) -> Option<LobbyPhase> {
        self.resort_hallway.map(|hall| hall.phase)
    }

    pub fn resort_hallway_dialogue(&self) -> Option<u8> {
        self.resort_hallway
            .filter(|hall| hall.phase == LobbyPhase::Dialogue)
            .map(|hall| hall.index)
    }

    pub fn resort_hallway_finish(&mut self) -> bool {
        self.resort_hallway.as_mut().is_some_and(Hallway::finish)
    }

    pub fn rooftop_camera_left(&self) -> Option<i32> {
        self.rooftop_pursuit.map(|_| {
            resort_pursuit::camera_left(
                self.actor.horizontal.position(),
                self.bounds.left,
                self.bounds.right,
            )
        })
    }

    pub fn is_rooftop_respawn(&self) -> bool {
        self.rooftop_death && matches!(self.recovery, Recovery::Absent { .. })
    }

    pub fn rooftop_pursuer(&self) -> Option<([f32; 2], bool)> {
        self.rooftop_pursuit.and_then(RooftopPursuit::position)
    }

    fn advance_rooftop_pursuit(&mut self, previous_y: f32) -> Option<RooftopContact> {
        let camera = self.rooftop_camera_left()?;
        let height = self.collider_height();
        let x = self.actor.horizontal.position() as f32 + self.actor.horizontal.remainder();
        let axis = self.actor.vertical.axis;
        let y = axis.position() as f32 + axis.remainder();
        let top = self.bounds.top as f32 + 8.0;
        let bottom = (self.bounds.bottom as f32 - 8.0).max(top);
        let center = (axis.position() as f32 - height as f32 / 2.0).clamp(top, bottom);
        let boss = self.rooftop_pursuit.as_mut()?;
        boss.step(camera, center);
        let contact = boss.contact(x, y, previous_y, height);
        if contact == RooftopContact::Bounce {
            if let Some(([_, boss_y], _)) = boss.position() {
                self.actor.vertical.axis = PixelAxis::new((boss_y - 11.0).floor() as i32);
            }
            self.actor.vertical.start_held_rise(-140.0);
            self.grip.stamina = 110.0;
            self.ordinary_dash = self.ordinary_dash.map(|old| DashControl {
                dream_unlocked: old.dream_unlocked,
                ..DashControl::default()
            });
            boss.retreat(camera);
        }
        Some(contact)
    }

    pub fn resort_suite_locked(&self) -> bool {
        self.resort_suite.is_some() && self.horizontal_handoff.is_none()
    }

    pub fn resort_suite_dialogue(&self) -> bool {
        self.resort_suite_locked() && self.resort_suite.is_some_and(Suite::dialogue)
    }

    pub fn resort_suite_cue(&mut self, id: u16) -> bool {
        if !self.resort_suite_dialogue() {
            return false;
        }
        let Some(scene) = self.resort_suite.as_mut() else {
            return false;
        };
        if !scene.cue(id) {
            return false;
        }
        if id == 2 {
            let block_id = scene.block_id;
            if let Some(block) = self
                .collision
                .dash_blocks
                .iter_mut()
                .flatten()
                .find(|block| block.persistent_id == Some(block_id))
            {
                block.intact = false;
            }
            self.broken_dash_blocks
                .entry(self.name.clone())
                .or_default()
                .insert(block_id);
        }
        true
    }

    pub fn resort_suite_finish(&mut self) -> bool {
        if !self.resort_suite.is_some_and(Suite::can_finish) {
            return false;
        }
        self.resort_suite = None;
        self.resort_suite_completed = true;
        true
    }

    pub fn resort_rooftop_locked(&self) -> bool {
        self.resort_rooftop.is_some()
            && self.up_handoff.is_none()
            && self.horizontal_handoff.is_none()
    }

    pub fn resort_ending_approach_active(&self) -> bool {
        self.rooftop_ending_run
            .is_some_and(RooftopEndingRun::approaching)
    }

    pub fn resort_ending_dialogue(&self) -> bool {
        self.rooftop_ending_run
            .is_some_and(RooftopEndingRun::dialogue)
    }

    pub fn resort_ending_impact_active(&self) -> bool {
        self.rooftop_ending_run
            .is_some_and(RooftopEndingRun::impact_active)
    }

    pub fn resort_ending_cue(&mut self, cue: u16) -> Option<u16> {
        self.rooftop_ending_run.as_mut()?.begin_impact(cue)
    }

    pub fn resort_ending_dialogue_finish(&mut self) -> bool {
        self.rooftop_ending_run
            .as_mut()
            .is_some_and(RooftopEndingRun::finish_dialogue)
    }

    pub fn resort_ending_collapsing(&self) -> bool {
        self.rooftop_ending_run
            .is_some_and(RooftopEndingRun::collapsing)
    }

    pub fn resort_ending_on_lower_floor(&self) -> bool {
        self.rooftop_ending_run
            .is_some_and(RooftopEndingRun::on_lower_floor)
    }

    pub fn resort_farewell_dialogue(&self) -> bool {
        self.rooftop_ending_run
            .is_some_and(RooftopEndingRun::farewell_dialogue)
    }

    pub fn resort_farewell_cue(&mut self, cue: u16) -> bool {
        let x = self.actor.horizontal.position();
        self.rooftop_ending_run
            .as_mut()
            .is_some_and(|run| run.begin_farewell_turn(cue, x))
    }

    pub fn resort_farewell_turn_active(&self) -> bool {
        self.rooftop_ending_run
            .is_some_and(RooftopEndingRun::farewell_turn_active)
    }

    pub fn resort_farewell_finish(&mut self) -> bool {
        let x = self.actor.horizontal.position();
        self.rooftop_ending_run
            .as_mut()
            .is_some_and(|run| run.finish_farewell(x, self.bounds.right))
    }

    pub fn resort_ending_exit_running(&self) -> bool {
        self.rooftop_ending_run
            .is_some_and(RooftopEndingRun::exit_running)
    }

    pub const RESORT_EXIT_WIPE_TICKS: u16 = RooftopEndingRun::EXIT_WIPE_TICKS;

    pub fn resort_exit_wipe_age(&self) -> Option<u16> {
        self.rooftop_ending_run?.exit_wipe_age()
    }

    pub fn resort_ending_at_preview_boundary(&self) -> bool {
        self.rooftop_ending_run
            .is_some_and(RooftopEndingRun::at_preview_boundary)
    }

    pub fn resort_rooftop_dialogue(&self) -> bool {
        self.resort_rooftop_locked() && self.resort_rooftop.is_some_and(RooftopIntro::dialogue)
    }

    pub fn resort_rooftop_walking(&self) -> bool {
        self.resort_rooftop
            .is_some_and(|scene| scene.walk().is_some())
    }

    pub fn resort_rooftop_cue(&mut self, id: u16) -> bool {
        let Some(scene) = &mut self.resort_rooftop else {
            return false;
        };
        if scene
            .cue(id, self.bounds.left, self.actor.horizontal.position())
            .is_none()
        {
            return false;
        }
        if id == 1 {
            self.grip.facing = -1;
        }
        true
    }

    pub fn resort_rooftop_finish(&mut self) -> bool {
        self.resort_rooftop
            .as_mut()
            .is_some_and(RooftopIntro::finish)
    }

    pub fn resort_clutter_controls_locked(&self) -> bool {
        self.resort_clutter_meeting
            .is_some_and(ClutterMeeting::locked)
    }

    pub fn resort_clutter_dialogue(&self) -> Option<u8> {
        self.resort_clutter_meeting
            .filter(|scene| scene.dialogue())
            .map(|scene| scene.index)
    }

    pub fn resort_clutter_finish(&mut self) -> bool {
        self.resort_clutter_meeting
            .as_mut()
            .is_some_and(ClutterMeeting::finish)
    }

    pub fn resort_clutter_talk(&mut self, auto: bool) -> bool {
        if !matches!(self.recovery, Recovery::Active) || self.horizontal_handoff.is_some() {
            return false;
        }
        let Some(scene) = self.resort_clutter_meeting.as_mut() else {
            return false;
        };
        let player = [
            self.actor.horizontal.position(),
            self.actor.vertical.axis.position(),
        ];
        if (scene.index == 3) != auto
            || self.resort_clutter_talks & (1 << scene.index) != 0
            || scene.locked()
            || !scene.near(player)
        {
            return false;
        }
        scene.start(player[0]);
        true
    }

    pub fn resort_lobby_completed(&self) -> bool {
        self.lobby_completed
    }

    pub fn resort_lobby_talk(&mut self) -> bool {
        if !matches!(self.recovery, Recovery::Active) || self.horizontal_handoff.is_some() {
            return false;
        }
        let x = self.actor.horizontal.position();
        let y = self.actor.vertical.axis.position();
        let bounds = SolidRect {
            left: x.saturating_sub(4),
            right: x.saturating_add(4),
            top: y.saturating_sub(self.collider_height()),
            bottom: y,
        };
        self.lobby
            .as_mut()
            .is_some_and(|lobby| lobby.talk(bounds, x))
    }

    pub fn resort_lobby_cue(&mut self, id: u16) -> Option<u16> {
        self.lobby.as_mut()?.cue(id)
    }

    pub fn resort_lobby_finish(&mut self) -> bool {
        self.lobby.as_mut().is_some_and(Lobby::finish)
    }

    fn update_clutter_solids(&mut self) {
        self.collision.clutter_solids = self
            .resort_clutter
            .iter()
            .filter_map(|b| b.solid(self.clutter_cleared))
            .chain(
                self.resort_buttons
                    .iter()
                    .map(|b| b.solid(self.clutter_cleared)),
            )
            .chain(self.resort_clutter_gates.iter().filter_map(|gate| {
                gate.blocked(self.resort_clutter_open, self.clutter_cleared)
                    .map(|(r, _)| r)
            }))
            .collect();
    }

    fn bash_clutter_button(&mut self, x: i32, y: i32) -> bool {
        let pressed = self
            .resort_buttons
            .iter()
            .find(|button| {
                let r = button.solid(self.clutter_cleared);
                !button.pressed(self.clutter_cleared)
                    && y == r.top
                    && x.saturating_sub(4) < r.right
                    && x.saturating_add(4) > r.left
            })
            .and_then(|b| b.color);
        let Some(color) = pressed else {
            return false;
        };
        self.clutter_cleared |= color.bit();
        self.clutter_press = Some(ClutterPress::new());
        self.resort_clutter_open = false;
        self.update_clutter_solids();
        true
    }

    pub fn resort_clutter_press_locked(&self) -> bool {
        self.clutter_press.is_some()
    }

    fn advance_clutter_buttons(&mut self) -> Option<()> {
        let x = self
            .actor
            .horizontal
            .position()
            .checked_sub(self.bounds.left)?;
        let y = self
            .actor
            .vertical
            .axis
            .position()
            .checked_sub(self.bounds.top)?;
        let mut moved = false;
        for button in &mut self.resort_buttons {
            let rider = self.actor.vertical.speed >= 0.0
                && button.solid(self.clutter_cleared).supports(x, y);
            let shift = button.step(rider, button.pressed(self.clutter_cleared), REFERENCE_DT)?;
            moved |= shift != 0;
            if rider && shift != 0 {
                self.actor.vertical.axis.advance(shift as f32)?;
            }
        }
        if moved {
            self.update_clutter_solids();
        }
        Some(())
    }

    fn step_clutter_press(&mut self, input: RoomInput) -> Option<RoomTick> {
        let mut press = self.clutter_press?;
        let mut motion = LocomotionTick {
            before_move_grounded: false,
            jumped: false,
            blocked_x: false,
            blocked_y: false,
        };
        if press.frozen != 0 {
            press.frozen -= 1;
        } else {
            let mut actor = self.actor;
            let block = |probe, x: i32, y: i32| {
                x.checked_sub(self.bounds.left)
                    .zip(y.checked_sub(self.bounds.top))
                    .is_none_or(|(x, y)| self.collision.blocks_standing(probe, x, y))
            };
            motion.before_move_grounded = actor
                .vertical
                .is_grounded(|y| block(CollisionProbe::Ground, actor.horizontal.position(), y))?;
            story::settle(&mut actor, motion.before_move_grounded, false, REFERENCE_DT);
            (motion.blocked_x, motion.blocked_y) = actor.integrate_velocity(REFERENCE_DT, block)?;
            self.actor = actor;
            self.advance_clutter_buttons()?;
            press.settling -= 1;
        }
        if press.settling == 0 {
            self.clutter_press = None;
            if let Some(control) = &mut self.ordinary_dash {
                let dream_unlocked = control.dream_unlocked;
                *control = DashControl {
                    dream_unlocked,
                    ..DashControl::default()
                };
            }
            self.grip.stamina = 110.0;
        } else {
            self.clutter_press = Some(press);
        }
        self.previous_jump_held = input.jump_held;
        Some(RoomTick {
            motion,
            left_bounds: false,
            side_exit: None,
        })
    }

    pub fn resort_clutter_markers(&self) -> impl Iterator<Item = ([i64; 4], ClutterColor)> + '_ {
        let offset = [i64::from(self.bounds.left), i64::from(self.bounds.top)];
        self.resort_clutter
            .iter()
            .filter_map(|b| b.solid(self.clutter_cleared).map(|r| (r, b.color)))
            .chain(self.resort_buttons.iter().map(|b| {
                (
                    b.solid(self.clutter_cleared),
                    b.color.unwrap_or(ClutterColor::Yellow),
                )
            }))
            .chain(
                self.resort_clutter_gates.iter().filter_map(|gate| {
                    gate.blocked(self.resort_clutter_open, self.clutter_cleared)
                }),
            )
            .map(move |(r, color)| {
                (
                    [
                        i64::from(r.left) + offset[0],
                        i64::from(r.top) + offset[1],
                        i64::from(r.right) + offset[0],
                        i64::from(r.bottom) + offset[1],
                    ],
                    color,
                )
            })
    }

    pub fn resort_dust_centers(&self) -> impl Iterator<Item = [f32; 2]> + '_ {
        self.dust_spinners.iter().map(|spinner| spinner.center)
    }

    pub fn has_resort_c_preview_dust(&self) -> bool {
        self.resort_c_preview_dust
    }

    /// High-contrast debug markers for the opt-in geometry preview.
    pub fn resort_c_dust_markers(&self) -> impl Iterator<Item = [i64; 4]> + '_ {
        self.resort_dust_centers()
            .filter(|_| self.resort_c_preview_dust)
            .map(|[x, y]| {
                let (x, y) = (x.round() as i64, y.round() as i64);
                [x - 6, y - 6, x + 6, y + 6]
            })
    }

    pub fn resort_tendril_markers(&self) -> impl Iterator<Item = ([i64; 4], u8)> + '_ {
        self.resort_triggers.iter().flat_map(TriggerStrip::markers)
    }

    pub fn is_dust_respawn(&self) -> bool {
        self.dust_death && matches!(self.recovery, Recovery::Absent { .. })
    }

    fn advance_resort_dust(&mut self) -> bool {
        let x = self.actor.horizontal.position();
        let y = self.actor.vertical.axis.position();
        let r = SolidRect {
            left: x.saturating_sub(4),
            top: y.saturating_sub(self.collider_height()),
            right: x.saturating_add(4),
            // The original checks player-collider components with the
            // hurtbox, two pixels shorter at the feet in both postures.
            bottom: y.saturating_sub(2),
        };
        let mut touched = false;
        for dust in &mut self.dust_spinners {
            touched |= dust.touches(r);
            dust.step();
        }
        touched
    }

    pub fn resort_lock_opening(&self) -> bool {
        self.resort_locks
            .as_ref()
            .is_some_and(|(_, _, locks)| locks.iter().any(RoomLock::is_opening))
    }

    pub fn resort_key_count(&self) -> usize {
        self.resort_locks
            .as_ref()
            .map_or(0, |(inventory, _, _)| inventory.count())
    }

    pub fn resort_lock_markers(&self) -> impl Iterator<Item = ([i64; 4], bool)> + '_ {
        let offset = [i64::from(self.bounds.left), i64::from(self.bounds.top)];
        self.resort_locks.iter().flat_map(move |(_, keys, locks)| {
            keys.iter()
                .filter(|key| !key.taken)
                .map(|key| (key.hitbox, true))
                .chain(
                    locks
                        .iter()
                        .filter(|lock| !lock.open)
                        .map(|lock| (lock.solid, false)),
                )
                .map(move |(r, key)| {
                    (
                        [
                            i64::from(r.left) + offset[0],
                            i64::from(r.top) + offset[1],
                            i64::from(r.right) + offset[0],
                            i64::from(r.bottom) + offset[1],
                        ],
                        key,
                    )
                })
        })
    }

    fn advance_resort_locks(&mut self) {
        let height = self.collider_height();
        let Some((inventory, keys, locks)) = &mut self.resort_locks else {
            return;
        };
        let x = self
            .actor
            .horizontal
            .position()
            .saturating_sub(self.bounds.left);
        let y = self
            .actor
            .vertical
            .axis
            .position()
            .saturating_sub(self.bounds.top);
        let mut opening = locks.iter().any(RoomLock::is_opening);
        let player = SolidRect {
            left: x.saturating_sub(4),
            right: x.saturating_add(4),
            top: y.saturating_sub(height),
            bottom: y,
        };
        for key in keys {
            key.observe(inventory, &self.name, player);
        }
        for (i, lock) in locks.iter_mut().enumerate() {
            if lock.is_opening() {
                lock.step(inventory, &self.name);
            } else if !opening && lock.begin(inventory, player) {
                self.collision.lock_solids[i] = None;
                let [tx, ty] = lock.center();
                let dx = tx - x;
                let from_y = y.saturating_sub(height / 2);
                let dy = ty - from_y;
                let steps = dx.abs().max(dy.abs()).max(1);
                if (1..=steps).any(|s| {
                    self.collision
                        .point_solid(x + dx * s / steps, from_y + dy * s / steps)
                }) {
                    lock.interrupt();
                } else {
                    opening = true;
                }
            }
            self.collision.lock_solids[i] = (!lock.open).then_some(lock.solid);
        }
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
        self.floor_springs = Some(SpringSet::from_room(level, true)?);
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
        let city_up = map.name == "1-ForsakenCity"
            && self.name == "lvl_5"
            && self.timed_side_handoffs
            && self.up_handoff.is_some();
        let mut motors: Vec<_> = ZipTrack::from_room(level)?
            .into_iter()
            .map(|track| ZipMotor::new_city_up_track(track, city_up))
            .collect();
        zip_mover::register_city_compact(&mut motors);
        if map.name == "1-ForsakenCity" && self.name == "lvl_9b" {
            let origin = [self.bounds.left, self.bounds.top];
            if let Some(checkpoint) = &mut self.spike_checkpoint {
                zip_mover::register_city_late_right_rider(&mut motors, |index, rect| {
                    checkpoint.field.attach_zip_top(index, rect, origin)
                });
            }
        }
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
        let origin = [self.bounds.left, self.bounds.top];
        let to_world = |left: i32, top: i32| {
            origin[0]
                .checked_add(left)
                .zip(origin[1].checked_add(top))
                .map(|(x, y)| [x, y])
        };
        let (blocks, paths): (Vec<_>, Vec<_>) = room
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
                let node = n.children.iter().find(|n| n.name == "node");
                let path = if let Some(node) = node {
                    let x = coord(node, "x").ok_or(BAD)?;
                    let y = coord(node, "y").ok_or(BAD)?;
                    to_world(
                        x.checked_add(right - left).ok_or(BAD)?,
                        y.checked_add(bottom - top).ok_or(BAD)?,
                    )
                    .ok_or(BAD)?;
                    let from = to_world(left, top).ok_or(BAD)?;
                    let to = to_world(x, y).ok_or(BAD)?;
                    let fast = n.attributes.iter().any(|(key, value)| {
                        *key == "fastMoving" && matches!(value, Value::Bool(true))
                    });
                    DreamPath::new(from, to, fast)
                } else {
                    None
                };
                Ok((
                    DreamRect {
                        body: SolidRect {
                            left,
                            top,
                            right,
                            bottom,
                        },
                        has_path: node.is_some(),
                        collidable: true,
                    },
                    path,
                ))
            })
            .collect::<Result<Vec<_>, TerrainError>>()?
            .into_iter()
            .unzip();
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
        self.dream_paths = paths;
        self.collision.dormant_dreams = Some(blocks);
        Ok(())
    }

    /// Unlock dream flight and start the current room's authored block paths.
    /// Old Site begins dormant; a direct room probe can explicitly unlock it.
    pub fn enable_dream_dash(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        if self.ordinary_dash.is_none() {
            return Err(TerrainError("dream dash requires ordinary dash"));
        }
        self.enable_dormant_dream_blocks(map)?;
        self.dream_paths_started = true;
        if let Some(control) = &mut self.ordinary_dash {
            control.dream_unlocked = true;
        }
        Ok(())
    }

    pub fn dream_blocks_enabled(&self) -> bool {
        self.collision.dormant_dreams.is_some()
    }

    pub fn enable_old_site_story(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        self.old_site_story = true;
        let phone = match self.name.as_str() {
            "lvl_13" => Some(PhoneKind::Dream),
            "lvl_end_6" => Some(PhoneKind::Awake),
            _ => None,
        };
        if let Some(kind) = phone {
            self.phone_scene = PhoneScene::from_room(
                Self::find_room(map, &self.name)?,
                [self.bounds.left, self.bounds.top],
                kind,
            )?;
        }

        if !matches!(
            self.name.as_str(),
            "lvl_3"
                | "lvl_4"
                | "lvl_5"
                | "lvl_6"
                | "lvl_7"
                | "lvl_8"
                | "lvl_9"
                | "lvl_9b"
                | "lvl_10"
        ) {
            return Ok(());
        }
        let room = Self::find_room(map, &self.name)?;
        if matches!(self.name.as_str(), "lvl_6" | "lvl_7" | "lvl_9" | "lvl_10") {
            self.switch_gate = SwitchGate::load(room)?;
            self.collision.switch_solid = self.switch_gate.as_ref().map(SwitchGate::solid);
        }
        const BAD: TerrainError = TerrainError("invalid Old Site pursuer geometry");
        let anchors = room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|group| &group.children)
            .filter(|n| n.name == "darkChaser")
            .take(9)
            .map(|chaser| {
                let x = coord(chaser, "x")
                    .and_then(|x| self.bounds.left.checked_add(x))
                    .filter(|x| x.checked_add(8).is_some())
                    .ok_or(BAD)?;
                let y = coord(chaser, "y")
                    .and_then(|y| self.bounds.top.checked_add(y))
                    .filter(|y| y.checked_sub(24).is_some())
                    .ok_or(BAD)?;
                Ok([x, y])
            })
            .collect::<Result<Vec<_>, TerrainError>>()?;
        if anchors.len() > 8 {
            return Err(BAD);
        }
        if self.badeline_intro_seen && !anchors.is_empty() {
            self.badeline_pursuit = Some(Pursuit::new(anchors.into_iter(), self.trail_pose()));
        } else if self.name == "lvl_3" {
            if let [anchor] = anchors.as_slice() {
                self.badeline_intro = Some(BadelineIntro {
                    anchor: *anchor,
                    age: None,
                    cues: 0,
                    reveal_age: None,
                    laughing: false,
                });
            }
        }
        Ok(())
    }

    fn inherit_old_site_story(&self, next: &mut Self, map: &Map<'_>) -> Result<(), TerrainError> {
        if self.old_site_story {
            next.badeline_intro_seen = self.badeline_intro_seen;
            next.enable_old_site_story(map)?;
        }
        Ok(())
    }

    pub fn old_site_phone_view(&self) -> Option<(PhoneKind, [i32; 2], bool, bool)> {
        self.phone_scene
            .map(|phone| (phone.kind, phone.feet, phone.handset, phone.shadow))
    }

    pub fn old_site_phone_dialogue(&self, kind: PhoneKind) -> bool {
        self.phone_scene
            .is_some_and(|scene| scene.kind == kind && scene.dialogue())
    }

    pub fn old_site_phone_ending(&self) -> bool {
        self.phone_scene.is_some_and(PhoneScene::ending)
    }

    pub fn old_site_phone_facing(&self) -> Option<Direction> {
        self.phone_scene
            .filter(|scene| scene.is_active())
            .map(|scene| {
                if scene.facing_left {
                    Direction::Left
                } else {
                    Direction::Right
                }
            })
    }

    pub fn old_site_phone_state(&self) -> Option<(PhoneKind, bool, bool)> {
        self.phone_scene
            .map(|scene| (scene.kind, scene.is_active(), scene.done()))
    }

    pub fn old_site_phone_cue(&mut self, id: u16) -> Option<u16> {
        (id == 0).then_some(())?;
        self.phone_scene.as_mut()?.reveal_shadow()
    }

    pub fn finish_old_site_phone(&mut self) -> bool {
        self.phone_scene
            .as_mut()
            .is_some_and(PhoneScene::confirm_dialogue)
    }

    pub fn old_site_awake_room(&self, map: &Map<'_>) -> Result<Self, TerrainError> {
        match self.old_site_phone_state() {
            Some((PhoneKind::Dream, true, true)) => (),
            _ => return Err(TerrainError("Old Site dream phonecall has not ended")),
        }
        let name = "lvl_end_0";
        let [x, y] = Self::spawn_at(map, name, 0)?;
        let mut next = Self::load(
            map,
            name,
            NormalLocomotion {
                horizontal: PixelAxis::new(x),
                horizontal_speed: 0.0,
                vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
            },
        )?;
        next.enable_ordinary_dash();
        next.enable_buffered_jump();
        next.enable_timed_side_handoffs();
        next.enable_old_site_story(map)?;
        next.enable_old_site_wake();
        next.enable_spike_respawn(map)?;
        next.enable_floor_springs(map)?;
        next.enable_zip_movers(map)?;
        next.enable_crumble_blocks(map)?;
        next.enable_falling_blocks(map)?;
        next.enable_dash_blocks(map)?;
        next.enable_dash_refills(map)?;
        Ok(next)
    }

    pub fn old_site_switch_markers(&self) -> impl Iterator<Item = ([i64; 4], Option<bool>)> + '_ {
        let project = |r: SolidRect| {
            let [x, y] = [i64::from(self.bounds.left), i64::from(self.bounds.top)];
            [
                x + i64::from(r.left),
                y + i64::from(r.top),
                x + i64::from(r.right),
                y + i64::from(r.bottom),
            ]
        };
        self.switch_gate.iter().flat_map(move |gate| {
            std::iter::once((project(gate.solid()), None)).chain(
                gate.controls()
                    .map(move |(switch, active)| (project(switch), Some(active))),
            )
        })
    }

    pub fn badeline_intro_active(&self) -> bool {
        !self.badeline_intro_seen && self.badeline_intro.is_some_and(|intro| intro.age.is_some())
    }

    pub fn badeline_intro_seen(&self) -> bool {
        self.badeline_intro_seen
    }

    pub fn badeline_dialogue_ready(&self) -> bool {
        !self.badeline_intro_seen
            && self
                .badeline_intro
                .and_then(|intro| intro.age)
                .is_some_and(|age| age >= 60)
    }

    pub fn badeline_intro_cue(&mut self, id: u16) -> Option<u16> {
        if !self.badeline_dialogue_ready() {
            return None;
        }
        let intro = self.badeline_intro.as_mut()?;
        if id != intro.cues {
            return None;
        }
        let wait = match id {
            0 => {
                self.grip.facing = -1;
                72
            }
            1 => {
                intro.reveal_age = Some(0);
                132
            }
            2 => {
                intro.laughing = true;
                12
            }
            3 => {
                intro.laughing = false;
                0
            }
            _ => return None,
        };
        intro.cues += 1;
        Some(wait)
    }

    pub fn badeline_intro_finish(&mut self) -> bool {
        if !self.badeline_dialogue_ready()
            || self.badeline_intro.is_none_or(|intro| intro.cues != 4)
        {
            return false;
        }
        let Some((origin, _)) = self.badeline_intro_visual() else {
            return false;
        };
        self.badeline_intro_seen = true;
        self.grip.facing = 1;
        self.badeline_pursuit = Some(Pursuit::new([origin].into_iter(), self.trail_pose()));
        true
    }

    fn trail_pose(&self) -> TrailPose {
        TrailPose {
            feet: [
                self.actor.horizontal.position(),
                self.actor.vertical.axis.position(),
            ],
            left: self.grip.facing < 0,
        }
    }

    pub fn badeline_ghosts(&self) -> impl Iterator<Item = ([f32; 2], bool)> + '_ {
        self.badeline_pursuit.iter().flat_map(Pursuit::visual)
    }

    pub fn is_badeline_respawn(&self) -> bool {
        self.badeline_death && matches!(self.recovery, Recovery::Absent { .. })
    }

    pub fn badeline_intro_visual(&self) -> Option<([i32; 2], bool)> {
        let intro = self.badeline_intro?;
        if self.badeline_intro_seen {
            return None;
        }
        // Camera motion and the reveal's particles are not part of this preview.
        let age = intro.reveal_age?;
        if age < 12 {
            return None;
        }
        let t = (f32::from(age - 12) / 60.0).min(1.0);
        let ease = if t < 0.5 {
            4.0 * t * t * t
        } else {
            let q = 1.0 - t;
            1.0 - 4.0 * q * q * q
        };
        let [x, y] = intro.anchor;
        Some((
            [
                x + (ease * 8.0).round() as i32,
                y - (ease * 24.0).round() as i32,
            ],
            intro.laughing,
        ))
    }

    pub fn badeline_intro_facing(&self) -> Option<Direction> {
        self.badeline_intro_active()
            .then_some(if self.grip.facing < 0 {
                Direction::Left
            } else {
                Direction::Right
            })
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
        self.advance_lifecycle(map, input, grip, dash_pressed, |runner, input, grip| {
            runner.step_dash_motion(input, grip, dash_pressed, None)
        })
    }

    pub fn step_with_buffered_dash_lifecycle(
        &mut self,
        map: &Map<'_>,
        input: RoomInput,
        grip: GripInput,
        dash: DashInput,
    ) -> Result<(RoomTick, LifecycleEvent), TerrainError> {
        self.step_with_dash_buttons_lifecycle(
            map,
            input,
            grip,
            DashButtons {
                ordinary: dash,
                crouch: DashInput::default(),
            },
        )
    }

    pub fn step_with_dash_buttons_lifecycle(
        &mut self,
        map: &Map<'_>,
        input: RoomInput,
        grip: GripInput,
        buttons: DashButtons,
    ) -> Result<(RoomTick, LifecycleEvent), TerrainError> {
        if self.reflection_swim.is_some() {
            return self.step_reflection_swim(map, input, grip, buttons);
        }
        self.advance_lifecycle(
            map,
            input,
            grip,
            buttons.ordinary.pressed,
            |runner, input, grip| runner.step_dash_motion(input, grip, false, Some(buttons)),
        )
    }

    /// Load only the first west red actor for the explicitly qualified B preview.
    pub fn enable_temple_b_first_red(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        const BAD: TerrainError = TerrainError("unsupported Mirror Temple B first red preview");
        if (map.name, self.name.as_str()) != ("5H-MirrorTemple", "lvl_a-00")
            || self.ordinary_dash.is_none()
            || !self.red_boosters.is_empty()
            || self.active_red_booster.is_some()
            || self.carried_red_booster.is_some()
        {
            return Err(BAD);
        }
        let spawn = Self::spawn_at(map, &self.name, 0)?;
        if [
            self.actor.horizontal.position(),
            self.actor.vertical.axis.position(),
        ] != spawn
        {
            return Err(BAD);
        }
        let room = Self::find_room(map, &self.name)?;
        self.red_boosters
            .push(room_booster::RedBooster::load_first_temple_b(room, spawn)?);
        Ok(())
    }

    /// Enable the outside entrance only for a fresh standalone Epilogue run.
    pub fn enable_epilogue_intro(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        const BAD: TerrainError = TerrainError("unsupported Epilogue entrance");
        if (map.name, self.name.as_str()) != ("8-Epilogue", "lvl_outside") {
            return Err(BAD);
        }
        if self.epilogue_intro.is_none() {
            let spawn = Self::single_spawn(map, &self.name)?;
            let intro = room_epilogue_intro::EpilogueIntro::new(spawn).ok_or(BAD)?;
            self.set_epilogue_intro_position(intro.frame())?;
            self.epilogue_intro = Some(intro);
        }
        Ok(())
    }

    pub fn epilogue_cabin_locked(&self) -> bool {
        self.epilogue_cabin
            .is_some_and(room_epilogue_intro::CabinDoor::locked)
    }

    pub fn epilogue_inside_cabin_locked(&self) -> bool {
        self.epilogue_cabin
            .is_some_and(room_epilogue_intro::CabinDoor::inside_locked)
    }

    /// The first inside textbox cue was reached. It does not expose a
    /// rendered textbox or accept dialogue controls.
    pub fn epilogue_cabin_textbox_ready(&self) -> bool {
        self.epilogue_cabin
            .is_some_and(room_epilogue_intro::CabinDoor::textbox_ready)
    }

    /// The outside scene requests the authored cabin spawn once. The caller
    /// replaces the room, so the outside scene cannot transfer twice.
    pub fn epilogue_cabin_arrival(&self, map: &Map<'_>) -> Result<Option<Self>, TerrainError> {
        let Some(door) = self.epilogue_cabin.filter(|door| door.can_transfer()) else {
            return Ok(None);
        };
        if (map.name, self.name.as_str()) != ("8-Epilogue", "lvl_outside") {
            return Err(TerrainError("unsupported Epilogue cabin transfer"));
        }
        let name = "lvl_inside";
        let [x, y] = Self::spawn_at(map, name, 0)?;
        let actor = NormalLocomotion {
            horizontal: PixelAxis::new(x),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
        };
        let mut next = Self::load(map, name, actor)?;
        if self.ordinary_dash.is_some() {
            next.enable_ordinary_dash();
        }
        next.previous_jump_held = self.previous_jump_held;
        next.epilogue_cabin = Some(door.begin_inside(y));
        Ok(Some(next))
    }

    fn set_epilogue_intro_position(
        &mut self,
        frame: room_epilogue_intro::EpilogueIntroFrame,
    ) -> Result<(), TerrainError> {
        self.actor.horizontal = PixelAxis::from_snapshot(frame.x, frame.carry_x)
            .ok_or(TerrainError("invalid Epilogue entrance position"))?;
        self.actor.horizontal_speed = 0.0;
        self.actor.vertical = NormalVertical::new(PixelAxis::new(frame.y), 0.0);
        Ok(())
    }

    pub fn enable_old_site_wake(&mut self) {
        if matches!(self.name.as_str(), "lvl_start" | "lvl_end_0") {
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
        self.advance_lifecycle(map, input, grip, false, Self::step_story_motion)
    }

    /// Run the measured bridge lifecycle without enabling scripted story cues.
    pub fn step_playable_lifecycle(
        &mut self,
        map: &Map<'_>,
        input: RoomInput,
        grip: GripInput,
    ) -> Result<(RoomTick, LifecycleEvent), TerrainError> {
        self.advance_lifecycle(map, input, grip, false, Self::step_grip_motion)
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
        let (row, phase) =
            self.advance_lifecycle(map, input, grip, false, |room, input, grip| {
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

    fn step_badeline_intro(&mut self, input: RoomInput) -> Option<RoomTick> {
        let intro = self.badeline_intro.as_mut()?;
        intro.age = Some(intro.age?.saturating_add(1));
        intro.reveal_age = intro.reveal_age.map(|age| age.saturating_add(1));
        let blocks = |probe, x: i32, y: i32| {
            x.checked_sub(self.bounds.left)
                .zip(y.checked_sub(self.bounds.top))
                .is_none_or(|(x, y)| self.collision.blocks_posture(probe, x, y, false))
        };
        let mut actor = self.actor;
        let grounded = actor
            .vertical
            .is_grounded(|y| blocks(CollisionProbe::Ground, actor.horizontal.position(), y))?;
        story::settle(&mut actor, grounded, false, REFERENCE_DT);
        let (blocked_x, blocked_y) = actor.integrate_velocity(REFERENCE_DT, blocks)?;
        self.actor = actor;
        self.previous_jump_held = input.jump_held;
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

    fn step_old_site_phone(&mut self, input: RoomInput) -> Option<RoomTick> {
        let scene = self.phone_scene.as_mut()?;
        let mut actor = self.actor;
        let blocks = |probe, x: i32, y: i32| {
            x.checked_sub(self.bounds.left)
                .zip(y.checked_sub(self.bounds.top))
                .is_none_or(|(x, y)| self.collision.blocks_posture(probe, x, y, false))
        };
        let grounded = actor
            .vertical
            .is_grounded(|y| blocks(CollisionProbe::Ground, actor.horizontal.position(), y))?;
        let mut moving = false;
        if let Some(walk) = scene.next_walk(actor.horizontal.position()) {
            let y = actor.vertical.axis.position();
            moving = walk.drive(&mut actor, REFERENCE_DT, |x| {
                blocks(CollisionProbe::Horizontal, x, y)
            });
            if !moving {
                scene.walked();
            }
        }
        story::settle(&mut actor, grounded, moving, REFERENCE_DT);
        let (blocked_x, blocked_y) = actor.integrate_velocity(REFERENCE_DT, blocks)?;
        self.actor = actor;
        self.grip.facing = if scene.facing_left { -1 } else { 1 };
        self.previous_jump_held = input.jump_held;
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

    fn step_resort_collapse(&mut self, input: RoomInput) -> Option<RoomTick> {
        let run = self.rooftop_ending_run.as_mut()?;
        let dt = run.fall_step(&mut self.actor, REFERENCE_DT)?;
        if dt == 0.0 {
            self.collision.release_ending_roof();
            self.grip.facing = 1;
        }
        let falling = self.actor.vertical.speed > 0.0;
        let (blocked_x, blocked_y) = if dt == 0.0 {
            (false, false)
        } else {
            self.actor.integrate_velocity(dt, |probe, x, y| {
                x.checked_sub(self.bounds.left)
                    .zip(y.checked_sub(self.bounds.top))
                    .is_none_or(|(x, y)| self.collision.blocks_posture(probe, x, y, false))
            })?
        };
        if falling && blocked_y {
            run.landed();
        }
        self.previous_jump_held = input.jump_held;
        Some(RoomTick {
            motion: LocomotionTick {
                before_move_grounded: false,
                jumped: dt == 0.0,
                blocked_x,
                blocked_y,
            },
            left_bounds: false,
            side_exit: None,
        })
    }

    fn step_resort_exit(&mut self, input: RoomInput) -> Option<RoomTick> {
        let run = self.rooftop_ending_run.as_mut()?;
        let blocks = |probe, x: i32, y: i32| {
            x.checked_sub(self.bounds.left)
                .zip(y.checked_sub(self.bounds.top))
                .is_none_or(|(x, y)| self.collision.blocks_posture(probe, x, y, false))
        };
        let grounded = self
            .actor
            .vertical
            .is_grounded(|y| blocks(CollisionProbe::Ground, self.actor.horizontal.position(), y))?;
        let moving = run.drive_exit(&mut self.actor, REFERENCE_DT);
        self.grip.facing = 1;
        story::settle(&mut self.actor, grounded, moving, REFERENCE_DT);
        let (blocked_x, blocked_y) = self.actor.integrate_velocity(REFERENCE_DT, blocks)?;
        run.advance(self.actor.horizontal_speed == 0.0);
        self.previous_jump_held = input.jump_held;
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

    fn step_resort_dialogue(&mut self, input: RoomInput) -> Option<RoomTick> {
        let mut refresh_gates = false;
        let mut actor = self.actor;
        let blocks = |probe, x: i32, y: i32| {
            x.checked_sub(self.bounds.left)
                .zip(y.checked_sub(self.bounds.top))
                .is_none_or(|(x, y)| self.collision.blocks_posture(probe, x, y, false))
        };
        let grounded = actor
            .vertical
            .is_grounded(|y| blocks(CollisionProbe::Ground, actor.horizontal.position(), y))?;
        let mut moving = false;
        let roof_holds_height = self.resort_rooftop.is_some() || self.rooftop_ending_run.is_some();
        if let Some(scene) = self.lobby.as_mut() {
            if let Some(walk) = scene.step(actor.horizontal.position()) {
                let y = actor.vertical.axis.position();
                moving = walk.drive(&mut actor, REFERENCE_DT, |x| {
                    blocks(CollisionProbe::Horizontal, x, y)
                });
                if !moving {
                    scene.stop_walk();
                }
            }
        } else if let Some(scene) = self.resort_hallway.as_mut() {
            scene.advance();
            if scene.phase == LobbyPhase::Open {
                self.resort_hallway_completed |= 1 << scene.index;
            }
        } else if let Some(scene) = self.resort_suite.as_mut() {
            if let Some(walk) = scene.approach(actor.horizontal.position()) {
                let y = actor.vertical.axis.position();
                moving = walk.drive(&mut actor, REFERENCE_DT, |x| {
                    blocks(CollisionProbe::Horizontal, x, y)
                });
                if !moving {
                    scene.finish_approach();
                }
            }
        } else if let Some(scene) = self.resort_rooftop.as_mut() {
            if let Some(walk) = scene.walk() {
                let y = actor.vertical.axis.position();
                moving = walk.drive(&mut actor, REFERENCE_DT, |x| {
                    blocks(CollisionProbe::Horizontal, x, y)
                });
                if !moving {
                    scene.stop_walking();
                }
            }
            if scene.advance() {
                let origin = scene.pursuit_origin();
                self.resort_rooftop = None;
                self.resort_rooftop_done = true;
                self.grip.facing = 1;
                let x = actor
                    .horizontal
                    .position()
                    .max(self.bounds.left.checked_add(170)?);
                if !blocks(
                    CollisionProbe::Horizontal,
                    x,
                    actor.vertical.axis.position(),
                ) {
                    actor.horizontal = PixelAxis::from_snapshot(x, actor.horizontal.remainder())?;
                }
                let camera = resort_pursuit::camera_left(
                    actor.horizontal.position(),
                    self.bounds.left,
                    self.bounds.right,
                );
                self.rooftop_pursuit = Some(RooftopPursuit::new(origin, camera));
            }
        } else if let Some(run) = &mut self.rooftop_ending_run {
            let y = actor.vertical.axis.position();
            moving = run.drive(&mut actor, REFERENCE_DT)
                || run.drive_farewell(&mut actor, REFERENCE_DT, |x| {
                    blocks(CollisionProbe::Horizontal, x, y)
                });
            if moving {
                self.grip.facing = actor.horizontal_speed.signum() as i32;
            } else if run.facing_back() {
                self.grip.facing = 1;
            }
        } else if let Some(scene) = self.resort_clutter_meeting.as_mut() {
            if let Some(walk) = scene.walk() {
                let y = actor.vertical.axis.position();
                moving = walk.drive(&mut actor, REFERENCE_DT, |x| {
                    blocks(CollisionProbe::Horizontal, x, y)
                });
                if !moving {
                    scene.walked();
                }
            }
            if scene.advance() {
                self.resort_clutter_talks |= 1 << scene.index;
                self.resort_clutter_open = scene.index < 3;
                refresh_gates = true;
            }
        }
        if roof_holds_height {
            // The authored rooftop walk holds the scene's starting elevation.
            actor.vertical.speed = 0.0;
        }
        story::settle(
            &mut actor,
            grounded || roof_holds_height,
            moving,
            REFERENCE_DT,
        );
        let (blocked_x, blocked_y) = actor.integrate_velocity(REFERENCE_DT, blocks)?;
        if let Some(run) = &mut self.rooftop_ending_run {
            if run.approaching() && blocked_x && moving {
                self.rooftop_ending_run = None;
            } else {
                run.advance(actor.horizontal_speed == 0.0);
            }
        }
        if refresh_gates {
            self.update_clutter_solids();
        }
        if self.resort_lobby_phase() == Some(LobbyPhase::Open) {
            self.collision.lobby_solid = None;
            self.lobby_completed = true;
        }
        self.actor = actor;
        self.previous_jump_held = input.jump_held;
        Some(RoomTick {
            motion: LocomotionTick {
                before_move_grounded: grounded || roof_holds_height,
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
        ordinary_dash_pressed: bool,
        move_actor: impl FnOnce(&mut Self, RoomInput, GripInput) -> Option<RoomTick>,
    ) -> Result<(RoomTick, LifecycleEvent), TerrainError> {
        if let Some(frame) = self
            .epilogue_intro
            .as_mut()
            .and_then(room_epilogue_intro::EpilogueIntro::advance)
        {
            self.set_epilogue_intro_position(frame)?;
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
                if frame.released {
                    LifecycleEvent::ControlsReady
                } else {
                    LifecycleEvent::Active
                },
            ));
        }
        if let Some(released) = self.advance_temple_void_wake() {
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
                if released {
                    LifecycleEvent::ControlsReady
                } else {
                    LifecycleEvent::Active
                },
            ));
        }
        if let Recovery::Active = self.recovery {
            if let Some(result) = self.advance_temple_descent(input)? {
                return Ok(result);
            }
        }
        if self.temple_c01_departure || self.old_site_awake_departure {
            self.previous_jump_held = input.jump_held;
            self.ended = true;
            return Ok((
                RoomTick {
                    motion: LocomotionTick {
                        before_move_grounded: true,
                        jumped: false,
                        blocked_x: false,
                        blocked_y: false,
                    },
                    left_bounds: false,
                    side_exit: Some(self.deferred_seam_side()),
                },
                LifecycleEvent::Active,
            ));
        }
        let event = match self.recovery {
            Recovery::Active if self.boost_auto_pause => {
                self.boost_auto_pause = false;
                LifecycleEvent::Active
            }
            Recovery::Active if self.refill_freeze > 0 => {
                self.refill_freeze -= 1;
                LifecycleEvent::Active
            }
            Recovery::Active if self.old_site_wake.is_some() || self.mirror_entrance.is_some() => {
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
            Recovery::Active if self.temple_void.is_some() => {
                return Ok((
                    self.step_temple_void(input, grip, ordinary_dash_pressed)?,
                    LifecycleEvent::Active,
                ));
            }
            Recovery::Active => {
                if let Some(door) = self.epilogue_cabin.as_mut().filter(|door| door.locked()) {
                    self.previous_jump_held = input.jump_held;
                    let feet = self
                        .actor
                        .vertical
                        .axis
                        .position()
                        .checked_sub(self.bounds.top);
                    door.advance(&mut self.actor, |x| {
                        x.checked_sub(self.bounds.left)
                            .zip(feet)
                            .is_none_or(|(x, y)| {
                                self.collision.blocks_posture(
                                    CollisionProbe::Horizontal,
                                    x,
                                    y,
                                    false,
                                )
                            })
                    })?;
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
                if self.mirror_b16_scene_locked() {
                    let row = self
                        .step_b16_scene_lead(input)
                        .ok_or(TerrainError("invalid Temple curtain walk"))?;
                    return Ok((row, LifecycleEvent::Active));
                }
                if self.temple_badeline_controls_locked() {
                    let row = self
                        .step_temple_badeline_intro(input)
                        .ok_or(TerrainError("invalid Temple Badeline intro motion"))?;
                    return Ok((row, LifecycleEvent::Active));
                }
                if self.mirror_theo_locked() {
                    let row = self
                        .step_mirror_theo(input)
                        .ok_or(TerrainError("invalid Theo mirror motion"))?;
                    return Ok((row, LifecycleEvent::Active));
                }
                if self.farewell_intro.is_some() && self.farewell_scripted() {
                    return Ok((self.step_farewell_visit(input)?, LifecycleEvent::Active));
                }
                if self.mirror_phone_facing().is_some() {
                    let row = self
                        .step_mirror_phone(input)
                        .ok_or(TerrainError("invalid Mirror Temple phone motion"))?;
                    return Ok((row, LifecycleEvent::Active));
                }
                if self.gondola_phase() != GondolaPhase::Exploring {
                    let row = self
                        .step_gondola(input)
                        .ok_or(TerrainError("invalid gondola preview motion"))?;
                    return Ok((row, LifecycleEvent::Active));
                }
                if self.clutter_press.is_some() {
                    let row = self
                        .step_clutter_press(input)
                        .ok_or(TerrainError("invalid resort switch motion"))?;
                    return Ok((row, LifecycleEvent::Active));
                }
                if self.resort_ending_collapsing() {
                    let row = self
                        .step_resort_collapse(input)
                        .ok_or(TerrainError("invalid Resort collapse motion"))?;
                    return Ok((row, LifecycleEvent::Active));
                }
                if self.resort_ending_exit_running() {
                    let row = self
                        .step_resort_exit(input)
                        .ok_or(TerrainError("invalid Resort exit motion"))?;
                    return Ok((row, LifecycleEvent::Active));
                }
                if self.lobby.is_some_and(Lobby::controls_locked)
                    || self.resort_hallway.is_some_and(Hallway::controls_locked)
                    || self.resort_clutter_controls_locked()
                    || self.resort_suite_locked()
                    || self.resort_rooftop_locked()
                    || (self.rooftop_ending_run.is_some() && self.horizontal_handoff.is_none())
                {
                    let row = self
                        .step_resort_dialogue(input)
                        .ok_or(TerrainError("invalid resort scene motion"))?;
                    return Ok((row, LifecycleEvent::Active));
                }
                if self.phone_scene.is_some_and(PhoneScene::is_active) {
                    let row = self
                        .step_old_site_phone(input)
                        .ok_or(TerrainError("invalid phone scene motion"))?;
                    return Ok((row, LifecycleEvent::Active));
                }
                if self.badeline_intro_active() {
                    let row = self
                        .step_badeline_intro(input)
                        .ok_or(TerrainError("invalid Old Site introduction motion"))?;
                    return Ok((row, LifecycleEvent::Active));
                }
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
                if !handing_off {
                    if let Some(boss) = &mut self.rooftop_pursuit {
                        if boss.freeze_world_next() {
                            boss.advance_hitstop();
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
                            ));
                        }
                    }
                }
                let dash_frozen = self
                    .ordinary_dash
                    .is_some_and(DashControl::freezes_world_next)
                    || self.red_booster_freezing();
                self.zip_lift.age();
                let mut moving_solid_crush =
                    !handing_off && !dash_frozen && self.advance_ridge_gates()?;
                if !handing_off && !dash_frozen {
                    for cloud in &mut self.clouds {
                        cloud.age_manual_lift();
                    }
                    // This shelf samples the prior rider posture before the
                    // player's update, including on the tick they leave.
                    self.advance_resort_shelves()?;
                    self.advance_travel_platforms()?;
                    self.advance_temple_gate();
                    self.advance_wind()?;
                    let height = self.collider_height();
                    for strip in &mut self.resort_triggers {
                        strip.advance(self.actor, height, REFERENCE_DT);
                    }
                }
                let start_gondola = !handing_off
                    && !dash_frozen
                    && self
                        .gondola
                        .as_mut()
                        .is_some_and(|scene| scene.sample(self.actor));
                if !handing_off {
                    // This room timer advances even during the short dash pause.
                    self.advance_b16_curtain();
                }
                // The first cue uses the settled hull from the preceding update.
                // Keep this update's normal approach intact before taking control.
                let cabin_cue = self.epilogue_cabin.is_some_and(|door| {
                    door.overlaps(
                        self.actor.horizontal.position(),
                        self.actor.vertical.axis.position(),
                        self.collider_height(),
                    )
                });
                let before_clouds = self.actor;
                let mut row =
                    move_actor(self, input, grip).ok_or(TerrainError("invalid actor movement"))?;
                let right_neighbor = || {
                    (row.side_exit == Some(SideExit::Right))
                        .then(|| self.side_neighbor(SideExit::Right))
                        .flatten()
                        .map(|(name, _)| name.as_str())
                };
                let temple_seam = map.name == "5-MirrorTemple"
                    && self.ordinary_dash.is_some()
                    && self.temple_awake_pair(right_neighbor());
                let old_site_seam = self.old_site_deferred_crossing(map.name, row.side_exit);
                if temple_seam || old_site_seam {
                    // The edge-crossing update still belongs to the source room.
                    // Preserve that ordinary pose and begin the room change next.
                    self.temple_c01_departure = temple_seam;
                    self.old_site_awake_departure = old_site_seam;
                    self.ended = false;
                    row.side_exit = None;
                    row.left_bounds = false;
                    return Ok((row, LifecycleEvent::Active));
                }

                if !handing_off && !dash_frozen && !row.left_bounds && row.side_exit.is_none() {
                    self.advance_temple_behind_gate();
                    self.advance_b16_floor_weight()
                        .ok_or(TerrainError("invalid Temple button support"))?;
                    self.observe_b16_scene_entry(before_clouds);
                }
                if !handing_off && !dash_frozen && !row.left_bounds && row.side_exit.is_none() {
                    if self.clutter_press.is_none() && !self.resort_buttons.is_empty() {
                        self.advance_clutter_buttons()
                            .ok_or(TerrainError("invalid resort button support"))?;
                    }
                    cloud::advance_room_clouds(
                        &mut self.collision,
                        &mut self.clouds,
                        before_clouds,
                        &mut self.actor,
                        [self.bounds.left, self.bounds.top],
                        row.motion.jumped,
                        self.grip.crouched,
                    )?;
                    if self.wind.active() {
                        let x = self
                            .actor
                            .horizontal
                            .position()
                            .saturating_sub(self.bounds.left);
                        let y = self
                            .actor
                            .vertical
                            .axis
                            .position()
                            .saturating_sub(self.bounds.top);
                        self.wind.observe(x, y, self.collider_height());
                    }
                }
                let quiet_rider = input.direction == Direction::Neutral
                    && !input.jump_held
                    && grip == GripInput::default()
                    && !dash_frozen
                    && self.ordinary_dash.is_some_and(|d| {
                        d.active.is_none() && d.dream_flight.is_none() && d.button_buffer == 0.
                    });
                if !handing_off
                    && !row.left_bounds
                    && row.side_exit.is_none()
                    && (self.advance_zip_movers(quiet_rider)?
                        | (!dash_frozen && self.advance_dream_paths()?))
                {
                    row.left_bounds = !self.in_bounds();
                    row.side_exit = self.side_exit();
                    self.ended = row.left_bounds || row.side_exit.is_some();
                }
                if !handing_off && !row.left_bounds && row.side_exit.is_none() {
                    self.advance_crumble_blocks()?;
                }
                if !handing_off
                    && !dash_frozen
                    && !row.left_bounds
                    && row.side_exit.is_none()
                    && !self.ridge_movers.is_empty()
                {
                    moving_solid_crush |=
                        self.advance_ridge_movers(input.direction, grip.motion)?;
                    row.left_bounds = !self.in_bounds();
                    row.side_exit = self.side_exit();
                    self.ended = row.left_bounds || row.side_exit.is_some();
                }
                if !handing_off
                    && !dash_frozen
                    && !row.left_bounds
                    && row.side_exit.is_none()
                    && !self.swap_blocks.is_empty()
                {
                    moving_solid_crush |= self.advance_swap_blocks()?;
                    row.left_bounds = !self.in_bounds();
                    row.side_exit = self.side_exit();
                    self.ended = row.left_bounds || row.side_exit.is_some();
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
                    self.advance_c10_gate_after_motion(&row, true);
                    self.advance_switch_gate()?;
                    self.update_spike_checkpoint();
                    if row.motion.before_move_grounded
                        && !row.motion.jumped
                        && !self.badeline_intro_seen
                    {
                        if let Some(intro) = &mut self.badeline_intro {
                            intro.age = Some(0);
                        }
                    }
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
                let chaser_death = if !handing_off
                    && !dash_frozen
                    && row.side_exit.is_none()
                    && !row.left_bounds
                {
                    let pose = self.trail_pose();
                    let height = self.collider_height();
                    self.badeline_pursuit.as_mut().is_some_and(|pursuit| {
                        pursuit.step(pose);
                        pursuit.touched(pose, height)
                    })
                } else {
                    false
                };
                let rooftop_death = !handing_off
                    && !dash_frozen
                    && row.side_exit.is_none()
                    && !row.left_bounds
                    && self.advance_rooftop_pursuit(
                        before_clouds.vertical.axis.position() as f32
                            + before_clouds.vertical.axis.remainder(),
                    ) == Some(RooftopContact::Hit);
                let dead_end_descent =
                    row.side_exit == Some(SideExit::Down) && self.down_portal_blocked();
                let dust_death = !handing_off
                    && !dash_frozen
                    && row.side_exit.is_none()
                    && !row.left_bounds
                    && self.advance_resort_dust();
                let crystal_death = !handing_off
                    && !dash_frozen
                    && row.side_exit.is_none()
                    && !row.left_bounds
                    && self.touches_temple_crystal();
                let player_height = self.collider_height();
                let tendril_death = !handing_off
                    && !dash_frozen
                    && row.side_exit.is_none()
                    && !row.left_bounds
                    && self
                        .resort_triggers
                        .iter_mut()
                        .any(|strip| strip.touch(self.actor, player_height));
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
                let death = if chaser_death
                    || moving_solid_crush
                    || dust_death
                    || crystal_death
                    || rooftop_death
                    || tendril_death
                    || dead_end_descent
                    || self.ordinary_dash.is_some_and(|c| c.dream_crash)
                {
                    let level = Self::find_room(map, &self.name)?;
                    let spawn = if rooftop_death && self.name == "lvl_roof00" {
                        [
                            self.bounds.left.saturating_add(170),
                            self.bounds.top.saturating_add(160),
                        ]
                    } else {
                        self.hazard_retry(map, level, crystal_death)?
                    };
                    Some((SPIKE_RELOAD_TICKS, spawn))
                } else {
                    None
                }
                .or_else(|| {
                    spike_death.map(|p| (SPIKE_RELOAD_TICKS, p.lateral_spawn.unwrap_or(p.spawn)))
                })
                .or_else(|| fall_death.map(|p| (DEATH_RELOAD_TICKS, p.spawn)));
                if let Some((ticks, spawn)) = death {
                    if let Some(scene) = self.gondola.as_mut() {
                        scene.reset();
                    }
                    self.badeline_death = chaser_death;
                    self.dust_death = dust_death;
                    self.temple_crystal_death = crystal_death;
                    self.rooftop_death = rooftop_death;
                    self.actor.horizontal_speed = 0.0;
                    self.actor.vertical.speed = 0.0;
                    self.recovery = Recovery::Absent {
                        ticks,
                        spawn,
                        fell: !chaser_death
                            && !moving_solid_crush
                            && !dust_death
                            && !crystal_death
                            && !rooftop_death
                            && !tendril_death
                            && spike_death.is_none(),
                    };
                    row.left_bounds = false;
                    row.side_exit = None;
                    return Ok((row, LifecycleEvent::Died));
                }
                if !handing_off && !row.left_bounds && row.side_exit.is_none() {
                    if !self.bounce_from_floor_spring()? && !dash_frozen {
                        let _ = wall_spring!(&mut *self);
                    }
                    if !dash_frozen {
                        self.advance_dash_refills();
                        self.observe_boosters();
                        self.advance_resort_locks();
                    }
                }
                if !handing_off && !dash_frozen && !row.left_bounds && row.side_exit.is_none() {
                    if start_gondola {
                        if let Some(scene) = self.gondola.as_mut() {
                            scene.start();
                            self.grip.current = None;
                            self.grip.crouched = false;
                        }
                    }
                    if let Some(door) = self.epilogue_cabin.as_mut().filter(|_| cabin_cue) {
                        door.lock();
                        self.grip.current = None;
                        self.jump_buffer = self.jump_buffer.map(|_| 0.0);
                        if let Some(dash) = self.ordinary_dash.as_mut() {
                            dash.active = None;
                            dash.button_buffer = 0.0;
                        }
                    }
                    self.sample_city_ending();
                    self.observe_mirror_theo();
                    if self.farewell_intro.is_some() && !ordinary_dash_pressed {
                        self.observe_farewell_crossing(before_clouds, input, grip, row);
                    }
                    // The cue samples the preceding pose. This ordinary update
                    // still finishes before the queued scene takes control.
                    self.observe_temple_badeline_intro(before_clouds);
                    if let Some(hall) = &mut self.resort_hallway {
                        hall.observe(self.actor.horizontal.position());
                    }
                    self.resort_clutter_talk(true);
                    if self.phone_scene.is_some() {
                        let x = self.actor.horizontal.position();
                        let y = self.actor.vertical.axis.position();
                        let player = SolidRect {
                            left: x.saturating_sub(4),
                            right: x.saturating_add(4),
                            top: y.saturating_sub(self.collider_height()),
                            bottom: y,
                        };
                        if let Some(scene) = self.phone_scene.as_mut() {
                            scene.observe(player);
                        }
                    }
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
                self.inherit_old_site_story(&mut fresh, map)?;
                self.inherit_resort_locks(&mut fresh, map)?;
                self.inherit_mirror_theo(&mut fresh);
                if let Some(camera) = fresh.rooftop_camera_left() {
                    let mut boss = RooftopPursuit::new(
                        [camera.saturating_sub(48), y.saturating_sub(32)],
                        camera,
                    );
                    boss.retreat(camera);
                    fresh.rooftop_pursuit = Some(boss);
                }
                if self.ordinary_dash.is_some() {
                    fresh.enable_ordinary_dash();
                }
                if self.resort_c_preview_dust {
                    fresh.load_resort_c_preview_dust(map)?;
                    if self.resort_c_first_shelf {
                        fresh.load_resort_c_first_shelf(map)?;
                    }
                }
                if self.ridge_camera.is_some() {
                    fresh.enable_ridge_first_camera(map)?;
                }
                fresh.timed_side_handoffs = self.timed_side_handoffs;
                if self.core_a_onward_closed {
                    fresh.bind_core_a_onward_closed(map)?;
                }
                if let Some(point) = &self.spike_checkpoint {
                    if let Some(lateral) = point.lateral_spawn {
                        fresh.spike_checkpoint =
                            fresh.build_spike_checkpoint(map, Some(lateral))?;
                        if let Some(reloaded) = &mut fresh.spike_checkpoint {
                            // Reloading at a lateral point does not make it an ordinary retry.
                            reloaded.spawn = point.spawn;
                        }
                    } else {
                        fresh.enable_spike_respawn(map)?;
                    }
                }
                if self.floor_springs.as_ref().is_some_and(|s| s.has_floor) {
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
                fresh.inherit_temple_gate(self);
                fresh.inherit_farewell_intro(self);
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
        let height = self.collider_height();
        let facing = self.grip.facing;
        let gripping = self.grip.current.is_some();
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
            let top_rider = solid.is_some_and(|r| {
                self.actor.vertical.speed >= 0.0
                    && y == i64::from(r.top)
                    && x - 4 < i64::from(r.right)
                    && x + 4 > i64::from(r.left)
            });
            let side = solid
                .filter(|r| {
                    block.climb_fall()
                        && y > i64::from(r.top)
                        && y - i64::from(height) < i64::from(r.bottom)
                })
                .map_or(0, |r| {
                    if x + 4 == i64::from(r.left) {
                        1
                    } else if x - 4 == i64::from(r.right) {
                        -1
                    } else {
                        0
                    }
                });
            let side_rider = gripping && side != 0 && side == facing;
            let ridden = top_rider || side_rider;
            let delta = block
                .advance(
                    ridden,
                    top_rider || side != 0,
                    &self.collision.terrain,
                    bottom,
                    REFERENCE_DT,
                )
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
                if side_rider {
                    // The attached movement keeps its own axis between ticks.
                    if let Some(climbing) = &mut self.grip.current {
                        climbing.axis = self.actor.vertical.axis;
                    }
                }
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

    fn advance_resort_shelves(&mut self) -> Result<(), TerrainError> {
        const BAD: TerrainError = TerrainError("sinking shelf coordinate overflow");
        if self.resort_shelves.is_empty() {
            return Ok(());
        }
        let crouched = self.grip.crouched;
        let x = self
            .actor
            .horizontal
            .position()
            .checked_sub(self.bounds.left)
            .ok_or(BAD)?;
        let axis = &mut self.actor.vertical.axis;
        let mut y = axis.position().checked_sub(self.bounds.top).ok_or(BAD)?;
        for shelf in &mut self.resort_shelves {
            let riding = self.collision.one_way_supports(shelf.slot, x, y);
            let top = shelf
                .step(riding.then_some(crouched), REFERENCE_DT)
                .ok_or(BAD)?;
            let delta = self.collision.move_one_way(shelf.slot, top, true);
            if riding && delta != 0 {
                let probe = if delta < 0 {
                    CollisionProbe::Up
                } else {
                    CollisionProbe::Down
                };
                y = carry_solid_rider(axis, y, delta, |next| {
                    self.collision.blocks_posture(probe, x, next, crouched)
                })
                .ok_or(BAD)?;
            }
        }
        Ok(())
    }

    /// Closed Core gate collision rectangles in world coordinates, for geometry previews.
    pub fn core_closed_gate_rectangles(&self) -> impl Iterator<Item = [i64; 4]> + '_ {
        let x = i64::from(self.bounds.left);
        let y = i64::from(self.bounds.top);
        self.collision
            .core_closed_slabs
            .iter()
            .flatten()
            .map(move |r| {
                [
                    x + i64::from(r.left),
                    y + i64::from(r.top),
                    x + i64::from(r.right),
                    y + i64::from(r.bottom),
                ]
            })
    }

    pub fn ridge_gate_rectangles(&self) -> impl Iterator<Item = [i64; 4]> + '_ {
        let x = i64::from(self.bounds.left);
        let y = i64::from(self.bounds.top);
        self.collision.ridge_solids.iter().flatten().map(move |r| {
            [
                x + i64::from(r.left),
                y + i64::from(r.top),
                x + i64::from(r.right),
                y + i64::from(r.bottom),
            ]
        })
    }

    /// Current arrow blocks in world coordinates, for the preview renderer.
    pub fn ridge_mover_rectangles(&self) -> impl Iterator<Item = [i64; 4]> + '_ {
        let x = i64::from(self.bounds.left);
        let y = i64::from(self.bounds.top);
        self.collision
            .ridge_mover_solids
            .iter()
            .flatten()
            .map(move |r| {
                [
                    x + i64::from(r.left),
                    y + i64::from(r.top),
                    x + i64::from(r.right),
                    y + i64::from(r.bottom),
                ]
            })
    }

    fn advance_ridge_movers(
        &mut self,
        horizontal: Direction,
        vertical: ClimbMotion,
    ) -> Result<bool, TerrainError> {
        const BAD: TerrainError = TerrainError("arrow block coordinate overflow");
        let crouched = self.grip.crouched;
        let height = self.collider_height();
        let mut crushed = false;
        for (i, mover) in self.ridge_movers.iter_mut().enumerate() {
            let from = mover.solid();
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
            let mut player = SolidRect {
                left: x.checked_sub(4).ok_or(BAD)?,
                top: y.checked_sub(height).ok_or(BAD)?,
                right: x.checked_add(4).ok_or(BAD)?,
                bottom: y,
            };
            let on_top = self.actor.vertical.speed >= 0.0 && from.is_some_and(|r| r.supports(x, y));
            let on_side = self.grip.current.is_some()
                && from.is_some_and(|r| {
                    (player.left == r.right || player.right == r.left)
                        && y > r.top
                        && player.top < r.bottom
                });
            self.collision.ridge_mover_solids[i] = None;
            let steering = if mover.vertical() {
                on_side.then_some(match horizontal {
                    Direction::Left => -1,
                    Direction::Neutral => 0,
                    Direction::Right => 1,
                })
            } else {
                on_top.then_some(match vertical {
                    ClimbMotion::Up => -1,
                    ClimbMotion::Hold => 0,
                    ClimbMotion::Down => 1,
                })
            };
            let path = mover
                .step(
                    on_top || on_side,
                    steering,
                    REFERENCE_DT,
                    |r| self.collision.solid_overlaps(r),
                    player,
                    |before, after| {
                        let Some(start) = from else {
                            return false;
                        };
                        let guard = if before.top != after.top {
                            on_top && after.top < before.top
                        } else {
                            on_side
                                && ((x < before.left && after.left < before.left)
                                    || (x > before.left && after.left > before.left))
                        };
                        guard
                            && self.collision.solid_overlaps(SolidRect {
                                left: player.left + (after.left - start.left),
                                top: player.top + (after.top - start.top),
                                right: player.right + (after.left - start.left),
                                bottom: player.bottom + (after.top - start.top),
                            })
                    },
                )
                .ok_or(BAD)?;
            let to = mover.solid();
            let rider = on_top || on_side;
            let (mut x, mut y) = (x, y);
            let mut last = from;
            for b in path.into_iter().flatten().chain(to) {
                let Some(a) = last.replace(b) else {
                    continue;
                };
                let dx = b.left - a.left;
                let dy = b.top - a.top;
                if dx == 0 && dy == 0 {
                    continue;
                }
                let overlaps = b.overlaps(player.left, player.top, player.right, player.bottom);
                let [push_x, push_y] = if rider {
                    [dx, dy]
                } else if !overlaps {
                    [0, 0]
                } else if dx < 0 {
                    [b.left - player.right, 0]
                } else if dx > 0 {
                    [b.right - player.left, 0]
                } else if dy < 0 {
                    [0, b.top - player.bottom]
                } else {
                    [0, b.bottom - player.top]
                };
                let carried_x = carry_solid_rider(&mut self.actor.horizontal, x, push_x, |next| {
                    self.collision
                        .blocks_posture(CollisionProbe::Horizontal, next, y, crouched)
                })
                .ok_or(BAD)?;
                let carried_y =
                    carry_solid_rider(&mut self.actor.vertical.axis, y, push_y, |next| {
                        let probe = if push_y < 0 {
                            CollisionProbe::Up
                        } else {
                            CollisionProbe::Down
                        };
                        self.collision
                            .blocks_posture(probe, carried_x, next, crouched)
                    })
                    .ok_or(BAD)?;
                player.left += carried_x - x;
                player.right += carried_x - x;
                player.top += carried_y - y;
                player.bottom += carried_y - y;
                x = carried_x;
                y = carried_y;
                crushed |= b.overlaps(player.left, player.top, player.right, player.bottom);
            }
            if let Some((a, b)) = from.zip(to).filter(|(a, b)| rider && a != b) {
                self.zip_lift.renew(
                    [a.left as f32, a.top as f32],
                    [b.left as f32, b.top as f32],
                    a.top != b.top,
                );
            }
            if from != to {
                if let Some(checkpoint) = &mut self.spike_checkpoint {
                    checkpoint.field.position_arrow(i, to);
                }
            }
            self.collision.ridge_mover_solids[i] = to;
        }
        Ok(crushed)
    }

    fn advance_ridge_gates(&mut self) -> Result<bool, TerrainError> {
        const BAD: TerrainError = TerrainError("ridge gate player coordinate overflow");
        if self.ridge_gates.is_empty() {
            return Ok(false);
        }
        let crouched = self.grip.crouched;
        let height = self.collider_height();
        let mut crushed = false;
        for (index, gate) in self.ridge_gates.iter_mut().enumerate() {
            let from = gate.solid();
            gate.step();
            let to = gate.solid();
            self.collision.ridge_solids[index] = to;
            let (Some(from), Some(to)) = (from, to) else {
                continue;
            };
            if from == to {
                continue;
            }
            let mut x = self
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
            let across = SolidRect {
                left: to.left,
                right: to.right,
                ..from
            };
            let dx = to.left - from.left;
            let dy = to.top - from.top;
            let player = |x: i32, y: i32| {
                [
                    x.saturating_sub(4),
                    y.saturating_sub(height),
                    x.saturating_add(4),
                    y,
                ]
            };
            let [l, t, r, b] = player(x, y);
            let push_x = dx != 0 && across.overlaps(l, t, r, b);
            let move_x = if push_x {
                if dx > 0 {
                    across.right.checked_sub(l)
                } else {
                    across.left.checked_sub(r)
                }
                .ok_or(BAD)?
            } else if rider {
                dx
            } else {
                0
            };
            self.collision.ridge_solids[index] = None;
            let ox = self.bounds.left;
            let oy = self.bounds.top;
            let result = self
                .actor
                .horizontal
                .advance_until_blocked(move_x as f32, |world| {
                    world.checked_sub(ox).is_none_or(|x| {
                        self.collision
                            .blocks_posture(CollisionProbe::Horizontal, x, y, crouched)
                    })
                })
                .ok_or(BAD)?;
            crushed |= push_x && result.blocked;
            x = self
                .actor
                .horizontal
                .position()
                .checked_sub(ox)
                .ok_or(BAD)?;
            let [l, t, r, b] = player(x, y);
            let push_y = dy != 0 && to.overlaps(l, t, r, b);
            let move_y = if push_y {
                if dy > 0 {
                    to.bottom.checked_sub(t)
                } else {
                    to.top.checked_sub(b)
                }
                .ok_or(BAD)?
            } else if rider {
                dy
            } else {
                0
            };
            let result = self
                .actor
                .vertical
                .axis
                .advance_until_blocked(move_y as f32, |world| {
                    world.checked_sub(oy).is_none_or(|y| {
                        self.collision.blocks_posture(
                            if move_y < 0 {
                                CollisionProbe::Up
                            } else {
                                CollisionProbe::Down
                            },
                            x,
                            y,
                            crouched,
                        )
                    })
                })
                .ok_or(BAD)?;
            crushed |= push_y && result.blocked;
            self.collision.ridge_solids[index] = Some(to);
        }
        Ok(crushed)
    }

    fn advance_travel_platforms(&mut self) -> Result<(), TerrainError> {
        const BAD: TerrainError = TerrainError("moving platform coordinate overflow");
        if self.travel_platforms.is_empty() {
            return Ok(());
        }
        let [ox, oy] = [self.bounds.left, self.bounds.top];
        let crouched = self.grip.crouched;
        let mut x = self
            .actor
            .horizontal
            .position()
            .checked_sub(ox)
            .ok_or(BAD)?;
        let mut y = self
            .actor
            .vertical
            .axis
            .position()
            .checked_sub(oy)
            .ok_or(BAD)?;
        for motor in &mut self.travel_platforms {
            let riding = self.actor.vertical.speed >= 0.0
                && self.collision.one_way_supports(motor.slot, x, y);
            let [left, top] = motor.step(riding, REFERENCE_DT).ok_or(BAD)?;
            let [dx, dy] = self.collision.move_span(motor.slot, left, top).ok_or(BAD)?;
            if !riding {
                continue;
            }
            if dx != 0 {
                x = carry_solid_rider(&mut self.actor.horizontal, x, dx, |next| {
                    self.collision
                        .blocks_posture(CollisionProbe::Horizontal, next, y, crouched)
                })
                .ok_or(BAD)?;
            }
            if dy != 0 {
                let probe = if dy < 0 {
                    CollisionProbe::Up
                } else {
                    CollisionProbe::Down
                };
                y = carry_solid_rider(&mut self.actor.vertical.axis, y, dy, |next| {
                    self.collision.blocks_posture(probe, x, next, crouched)
                })
                .ok_or(BAD)?;
            }
        }
        Ok(())
    }

    fn advance_wind(&mut self) -> Result<(), TerrainError> {
        const BAD: TerrainError = TerrainError("wind actor coordinate overflow");
        let dx = self.wind.step(REFERENCE_DT);
        if dx == 0.0 || self.attached() || self.ordinary_dash.is_some_and(|c| c.active.is_some()) {
            return Ok(());
        }
        let y = self
            .actor
            .vertical
            .axis
            .position()
            .checked_sub(self.bounds.top)
            .ok_or(BAD)?;
        let crouched = self.grip.crouched;
        self.actor
            .horizontal
            .advance_until_blocked(dx, |world| {
                world.checked_sub(self.bounds.left).is_none_or(|x| {
                    self.collision
                        .blocks_posture(CollisionProbe::Horizontal, x, y, crouched)
                })
            })
            .ok_or(BAD)?;
        Ok(())
    }

    fn advance_zip_movers(&mut self, neutral: bool) -> Result<bool, TerrainError> {
        let carried = zip_mover::advance_room_motors(
            self.zip_movers.as_deref_mut(),
            &mut self.actor,
            &mut self.grip.crouched,
            &mut self.collision,
            &mut self.zip_lift,
            [self.bounds.left, self.bounds.top],
            zip_mover::ZipControl {
                quiet: neutral,
                side_facing: self.grip.current.map(|_| self.grip.facing),
            },
        )?;
        if self.name == "lvl_9b" {
            if let Some(checkpoint) = &mut self.spike_checkpoint {
                checkpoint.field.position_zip(&self.collision.zip_solids);
            }
        }
        Ok(carried)
    }

    fn advance_switch_gate(&mut self) -> Result<(), TerrainError> {
        const BAD: TerrainError = TerrainError("switch gate player coordinate overflow");
        if self.switch_gate.is_none() {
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
        let player = SolidRect {
            left: x.checked_sub(4).ok_or(BAD)?,
            right: x.checked_add(4).ok_or(BAD)?,
            top: y.checked_sub(self.collider_height()).ok_or(BAD)?,
            bottom: y,
        };
        let gate = self.switch_gate.as_mut().ok_or(BAD)?;
        let from = gate.solid();
        gate.step(player);
        let to = gate.solid();
        if from != to {
            if self.name == "lvl_c-09" {
                if let Some(checkpoint) = &mut self.spike_checkpoint {
                    checkpoint
                        .field
                        .move_switch_gate(to.left - from.left, to.top - from.top);
                }
            }
            for dust in &mut self.dust_spinners {
                dust.follow_solid(from, to, [self.bounds.left, self.bounds.top]);
            }
        }
        if from != to && self.actor.vertical.speed >= 0.0 && from.supports(x, y) {
            self.collision.switch_solid = None;
            let crouched = self.grip.crouched;
            let translated_x =
                carry_solid_rider(&mut self.actor.horizontal, x, to.left - from.left, |x| {
                    self.collision
                        .blocks_posture(CollisionProbe::Horizontal, x, y, crouched)
                })
                .ok_or(BAD)?;
            carry_solid_rider(&mut self.actor.vertical.axis, y, to.top - from.top, |y| {
                self.collision.blocks_posture(
                    if to.top < from.top {
                        CollisionProbe::Up
                    } else {
                        CollisionProbe::Down
                    },
                    translated_x,
                    y,
                    crouched,
                )
            })
            .ok_or(BAD)?;
        }
        self.collision.switch_solid = Some(to);
        Ok(())
    }

    fn advance_dream_paths(&mut self) -> Result<bool, TerrainError> {
        const BAD: TerrainError = TerrainError("dream block path coordinate overflow");
        if !self.dream_paths_started {
            return Ok(false);
        }
        let crouched = self.grip.crouched;
        let dreaming = self.is_dream_dashing();
        let mut carried = false;
        for (i, path) in self.dream_paths.iter_mut().enumerate() {
            let Some(path) = path else { continue };
            let Some(old) = self
                .collision
                .dormant_dreams
                .as_ref()
                .and_then(|v| v.get(i))
                .copied()
            else {
                return Err(BAD);
            };
            let before = path.position();
            path.advance();
            let [left, top] = path.position().map(|pos| pos.round_ties_even() as i32);
            let left = left.checked_sub(self.bounds.left).ok_or(BAD)?;
            let top = top.checked_sub(self.bounds.top).ok_or(BAD)?;
            let from = old.body;
            let to = SolidRect {
                left,
                top,
                right: left.checked_add(from.right - from.left).ok_or(BAD)?,
                bottom: top.checked_add(from.bottom - from.top).ok_or(BAD)?,
            };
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
            let inside = dreaming
                && from.overlaps(
                    x.checked_sub(4).ok_or(BAD)?,
                    y.checked_sub(11).ok_or(BAD)?,
                    x.checked_add(4).ok_or(BAD)?,
                    y,
                );
            let standing = self.actor.vertical.speed >= 0.0 && from.supports(x, y);
            if (inside || standing) && from != to {
                // A moving top is not an obstacle to its own rider.
                self.collision.dormant_dreams.as_mut().ok_or(BAD)?[i].collidable = false;
                let mut actor = self.actor;
                let moved = (|| {
                    let x = carry_solid_rider(
                        &mut actor.horizontal,
                        x,
                        to.left.checked_sub(from.left)?,
                        |x| {
                            self.collision.blocks_posture(
                                CollisionProbe::Horizontal,
                                x,
                                y,
                                crouched,
                            )
                        },
                    )?;
                    carry_solid_rider(
                        &mut actor.vertical.axis,
                        y,
                        to.top.checked_sub(from.top)?,
                        |y| {
                            let probe = if to.top < from.top {
                                CollisionProbe::Up
                            } else {
                                CollisionProbe::Down
                            };
                            self.collision.blocks_posture(probe, x, y, crouched)
                        },
                    )
                })();
                self.collision.dormant_dreams.as_mut().ok_or(BAD)?[i].collidable = true;
                moved.ok_or(BAD)?;
                self.actor = actor;
                self.zip_lift
                    .renew(before, path.position(), to.top != from.top);
                carried = true;
            }
            self.collision.dormant_dreams.as_mut().ok_or(BAD)?[i].body = to;
        }
        Ok(carried)
    }

    /// World-space positions of active paths, before collision rounding.
    pub fn active_dream_path_positions(&self) -> impl Iterator<Item = [f32; 2]> + '_ {
        self.dream_paths_started
            .then_some(self.dream_paths.iter().flatten())
            .into_iter()
            .flatten()
            .map(|path| path.position())
    }

    fn bounce_from_floor_spring(&mut self) -> Result<bool, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid spring bounce displacement");
        let Some(spring) = self
            .floor_springs
            .iter()
            .flatten()
            .find(|spring| spring.catches(self.actor, self.grip.crouched))
            .copied()
        else {
            return Ok(false);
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
        Ok(true)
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
        let eligible = self.c10_direct_update_eligible();
        let row = self.step_grip_motion(input, grip_input)?;
        self.advance_c10_gate_after_motion(&row, eligible);
        Some(row)
    }

    fn step_grip_motion(&mut self, input: RoomInput, grip: GripInput) -> Option<RoomTick> {
        self.step_with_grip_dt(input, grip, REFERENCE_DT, false)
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
        let eligible = self.c10_direct_update_eligible();
        let row = self.step_dash_motion(input, grip, pressed, None)?;
        self.advance_c10_gate_after_motion(&row, eligible);
        Some(row)
    }

    // The lifecycle supplies its own settled-world update. In particular,
    // a dash call without a dash owner must not re-enter the public grip wrapper.
    fn step_dash_motion(
        &mut self,
        input: RoomInput,
        grip: GripInput,
        pressed: bool,
        buttons: Option<DashButtons>,
    ) -> Option<RoomTick> {
        if self.ordinary_dash.is_none() {
            self.step_grip_motion(input, grip)
        } else {
            self.step_dash_button(input, grip, pressed, buttons)
        }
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
            let inside = local(x, y).is_some_and(|(x, y)| {
                collision.dream_flight_posture(x, y, false, self.dream_paths_started)
            });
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
        grip.returning_swap_rise &= input.jump_held && !grounded && actor.vertical.speed < 0.0;
        grip.advance_wall_boost(&mut actor, input.direction, dt);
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
        let mut next_wall_boost = None;
        if let Some(mut climbing) = grip.current {
            let side = grip.facing;
            let wall_x = x.checked_add(side)?;
            let has_wall = solid(wall_x, y);
            let one_up = y.checked_sub(1)?;
            // At the measured right-hand rims, holding Up stops a
            // grip short of hopping, but a deliberate jump can leave it.
            // Neither grip boundary is a solid or a damage collider.
            let climb_cap = if side == 1 && has_wall && grip_input.motion == ClimbMotion::Up {
                self.temple_b19_rims
                    .into_iter()
                    .flatten()
                    .find_map(|(face, cap, remainder)| (x == face).then_some((cap, remainder)))
            } else {
                None
            };
            let at_rim = |axis: PixelAxis, (cap, remainder)| {
                axis.position() < cap || axis.position() == cap && axis.remainder() <= remainder
            };
            let on_rim = climb_cap.is_some_and(|cap| at_rim(climbing.axis, cap));
            let ceiling = solid(x, one_up) || on_rim;
            let (lx, ly) = local(x, y)?;
            let hand_x = lx.checked_add(if side > 0 { 4 } else { -5 })?;
            let supports_hand = |r: SolidRect, dy: i32| {
                (r.left..r.right).contains(&hand_x)
                    && (r.top..r.bottom).contains(&ly.saturating_sub(dy))
            };
            let swap_hand = |dy: i32, at_stop: bool| {
                self.name == "lvl_b-01b"
                    && self.swap_blocks.iter().any(|block| {
                        (!at_stop
                            || block.extending()
                                && block.world_position([0, 0]) == Some([128.0, 96.0]))
                            && supports_hand(block.solid(), dy)
                    })
            };
            let hand = |dy: i32| {
                let hand_y = ly.saturating_sub(dy);
                collision
                    .terrain
                    .tile_is_solid(hand_x.div_euclid(8), hand_y.div_euclid(8))
                    || self.falling_blocks.iter().flatten().any(|block| {
                        block.climb_fall() && block.solid().is_some_and(|r| supports_hand(r, dy))
                    })
                    || swap_hand(dy, false)
                    || (side == -1
                        && self
                            .zip_movers
                            .iter()
                            .flatten()
                            .any(|motor| motor.city_late_grip_hand(hand_x, hand_y)))
            };
            let slips_if_idle = !on_rim && !hand(7) && !hand(11);
            let can_hop = grip_input.held
                && !jump.pressed
                && ((has_wall
                    && !ceiling
                    && grip_input.motion == ClimbMotion::Up
                    && climbing.lockout() - dt <= 0.0
                    && slips_if_idle)
                    || (!has_wall && climbing.speed < 0.0));
            let away = if side > 0 {
                Direction::Left
            } else {
                Direction::Right
            };
            let lift = self.zip_lift.boost();
            // The measured west grab inherits the returning swap's prior rider lift.
            // Keep the existing stopped-face and static-wall jump gates separate.
            let returning_swap_jump = self.name == "lvl_b-01b"
                && side == 1
                && input.direction != Direction::Neutral
                && lift[0] > 0.0
                && lift[1] == 0.0
                && self.swap_blocks.iter().any(|block| {
                    let body = block.solid();
                    !block.extending()
                        && hand_x == body.left
                        && (supports_hand(body, 7) || supports_hand(body, 11))
                });
            let jump_from_grab = self.ordinary_dash.is_some()
                && grip_input.held
                && jump.pressed
                && has_wall
                && (returning_swap_jump
                    || lift == [0.0; 2]
                        && (collision.tile_blocks_posture(lx.checked_add(side)?, ly, false)
                            || swap_hand(7, true)
                            || swap_hand(11, true)));
            if jump_from_grab {
                grip.returning_swap_rise = returning_swap_jump;
                grip.current = None;
                if input.direction == away {
                    // The away input uses a regular wall jump and keeps stamina.
                    grip.forced_move = 0.16;
                    grip.forced_direction = away;
                    actor.horizontal_speed = -130.0 * side as f32;
                } else {
                    if !grounded {
                        grip.stamina -= 27.5;
                    }
                    if input.direction == Direction::Neutral {
                        next_wall_boost = Some(WallBoost {
                            away,
                            remaining: 0.2,
                            sampled_away: false,
                        });
                    } else {
                        actor.horizontal_speed += 40.0 * side as f32;
                    }
                }
                if returning_swap_jump {
                    actor.horizontal_speed += lift[0];
                }
                actor.vertical.start_wall_jump();
                tick.jumped = true;
                let launch_speed = actor.horizontal_speed;
                (tick.blocked_x, tick.blocked_y) = actor.integrate_velocity(dt, blocked)?;
                if input.direction != away && tick.blocked_x && grip.wall_retention.is_none() {
                    grip.wall_retention =
                        Some(WallRetention::new(launch_speed, returning_swap_jump));
                }
            } else if can_hop || !has_wall || !grip_input.held || jump.pressed {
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
                if let Some((cap, remainder)) = climb_cap.filter(|&cap| at_rim(climbing.axis, cap))
                {
                    climbing.axis = PixelAxis::from_snapshot(cap, remainder)?;
                    climbing.speed = 0.0;
                }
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
            let mut retried_wall_speed = None;
            if let Some(retention) = grip.wall_retention {
                let approach = if retention.speed < 0.0 { -1 } else { 1 };
                grip.wall_retention = if actor.horizontal_speed * retention.speed < 0.0 {
                    None
                } else if !solid(x.checked_add(approach)?, y) {
                    actor.horizontal_speed = retention.speed;
                    if retention.retry_after_clip {
                        retried_wall_speed = retention.aged(dt);
                    }
                    None
                } else {
                    retention.aged(dt)
                };
            }
            let may_attach = grip_input.held
                && !forced
                && !grip.crouched
                && grip.stamina >= 20.0
                && actor.vertical.speed >= 0.0
                && actor.horizontal_speed * side as f32 >= 0.0;
            let probe_wall = |feet| {
                x.checked_add(2 * side).is_some_and(|target| {
                    (bounds.left..bounds.right).contains(&target) && solid(target, feet)
                })
            };
            let grab_y = if !may_attach {
                None
            } else if probe_wall(y) {
                Some(y)
            } else {
                // A held grab from just under this one face samples two
                // pixels up. Preserve both axes' fractional positions.
                self.temple_b19_hanger.and_then(|(face, underside)| {
                    let corrected = y.checked_sub(2)?;
                    (side == 1
                        && x == face
                        && y == underside.checked_add(12)?
                        && self.ordinary_dash.is_some()
                        && actor.vertical.speed > 0.0
                        && !solid(x, corrected)
                        && probe_wall(corrected))
                    .then_some(corrected)
                })
            };
            if let Some(feet) = grab_y {
                if feet != y {
                    actor.vertical.axis =
                        PixelAxis::from_snapshot(feet, actor.vertical.axis.remainder())?;
                }
                let snap = x.checked_add(side)?;
                if !solid(snap, feet) {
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
                grip.wall_boost = None;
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
                if grounded
                    && grip.crouched
                    && grip_input == GripInput::default()
                    && !forced
                    && direction == Direction::Neutral
                    && !jump.pressed
                    && !jump.held
                {
                    zip_mover::city_compact_nudge(
                        self.zip_movers.as_deref_mut(),
                        collision,
                        [bounds.left, bounds.top],
                        &mut actor,
                        dt,
                    )?;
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
                        grip.wall_retention = Some(WallRetention::new(speed, false));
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
                    let hit_retention_wall = Cell::new(false);
                    let hit_b09_gate_rim = Cell::new(false);
                    let (step, speed) = self.step_normal_room_motion(
                        &mut actor,
                        direction,
                        jump,
                        NormalPosture {
                            fast_fall: down,
                            crouched: grip.crouched,
                            dash_floor_snap,
                            // Only the narrow ceiling edge measured after a
                            // held rise off this room's returning swap.
                            upward_corner: self.name == "lvl_b-01b"
                                && grip.returning_swap_rise
                                && y == -172
                                && (3614..=3618).contains(&x),
                            slide_cap,
                            jump_lift: cloud::supported_jump_lift(
                                self.zip_lift.boost(),
                                local(x, y),
                                grounded,
                                &self.clouds,
                                &self.collision,
                            ),
                        },
                        dt,
                        |probe, x, y| {
                            let hit = posture_collision(probe, x, y);
                            if hit
                                && probe == CollisionProbe::Horizontal
                                && local(x, y).is_some_and(|(lx, ly)| {
                                    let dream = collision.dormant_dream_blocks_posture(
                                        lx,
                                        ly,
                                        grip.crouched,
                                    );
                                    let city_cap = self.city_3b_cap
                                        && direction == Direction::Right
                                        && !grip.crouched
                                        && x == 981
                                        && matches!(y, -580 | -568)
                                        && !dream
                                        && collision.tile_blocks_posture(lx, ly, false);
                                    dream
                                        || city_cap
                                        || self.east_lip_retention(direction, grip.crouched, lx, ly)
                                })
                            {
                                hit_retention_wall.set(true);
                            }
                            // The short right jump clips the lower gate rim
                            // for one update, then regains its attempted speed.
                            if hit
                                && probe == CollisionProbe::Horizontal
                                && self.temple_depths_b09
                                && direction == Direction::Right
                                && !grip.crouched
                                && x == 4421
                                && y == -670
                                && collision.temple_passage_solids
                                    [room_temple_gate::B09_CLOSED_GATE_SLOT]
                                    .is_some()
                            {
                                hit_b09_gate_rim.set(true);
                            }
                            hit
                        },
                    )?;
                    tick = step;
                    if tick.blocked_x && grip.wall_retention.is_none() {
                        // A returning face can let the attempted run move only
                        // one pixel. Retain the damped speed if it clips again.
                        grip.wall_retention =
                            if let Some(retention) = retried_wall_speed.filter(|_| !tick.jumped) {
                                Some(WallRetention { speed, ..retention })
                            } else if hit_retention_wall.get() || hit_b09_gate_rim.get() {
                                Some(WallRetention::new(speed, false))
                            } else {
                                None
                            };
                    }
                }
            }
        }
        if tick.jumped {
            grip.wall_boost = next_wall_boost;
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
        self.automatic_jump |= self.collision.take_reflection_rebound();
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
}

#[cfg(test)]
mod fall_limit_tests {
    use super::{FallCheckpoint, FallLimit};

    #[test]
    fn both_fall_limits_are_strict() {
        for (limit, safe, lost) in [(FallLimit::Feet(4), 4, 5), (FallLimit::ActorTop(4), 15, 16)] {
            let pit = FallCheckpoint {
                spawn: [0; 2],
                limit,
            };
            assert!(!pit.passed(safe, 11));
            assert!(pit.passed(lost, 11));
        }
    }
}

#[cfg(test)]
mod core_a_onward_tests {
    use super::*;
    use std::borrow::Cow;

    #[test]
    fn core_a_gate_requires_arrival_and_survives_its_own_respawn() {
        let node = |name, attributes, children| Node {
            name,
            attributes,
            children,
        };
        let deck = node(
            "node",
            vec![("x", Value::Byte(40)), ("y", Value::Byte(144))],
            vec![],
        );
        let door = node(
            "heartGemDoor",
            vec![
                ("x", Value::Byte(40)),
                ("y", Value::Byte(120)),
                ("width", Value::Byte(40)),
                ("height", Value::Byte(64)),
                ("requires", Value::Byte(4)),
            ],
            vec![deck],
        );
        let room = node(
            "level",
            vec![
                ("name", Value::Text(Cow::Borrowed("lvl_02"))),
                ("x", Value::Int(560)),
                ("y", Value::Int(-80)),
                ("width", Value::Byte(128)),
                ("height", Value::Byte(184)),
            ],
            vec![node("entities", vec![], vec![door])],
        );
        let mut map = Map {
            name: "9-Core",
            root: node("Map", vec![], vec![node("levels", vec![], vec![room])]),
        };
        let mut actor = NormalLocomotion {
            horizontal: PixelAxis::new(572),
            horizontal_speed: 90.,
            vertical: NormalVertical::new(PixelAxis::new(-16), 0.),
        };
        actor.horizontal.advance(0.25).unwrap();
        let mut receiver = RoomRun::load(&map, "lvl_02", actor).unwrap();
        let expected = [[600, -112, 640, 40], [600, 40, 640, 132]];
        assert!(!receiver.core_a_onward_closed);
        assert!(receiver.mount_core_a_onward_closed_preview(&map).is_err());
        receiver.horizontal_handoff = Some(HorizontalHandoff {
            target_x: 576,
            target_y: -16,
            remaining: 40,
        });
        map.name = "another-chapter";
        assert!(receiver.mount_core_a_onward_closed_preview(&map).is_err());
        map.name = "9-Core";
        receiver.mount_core_a_onward_closed_preview(&map).unwrap();
        assert_eq!(receiver.actor, actor);
        assert_eq!(receiver.horizontal_handoff.unwrap().remaining, 40);
        assert_eq!(
            receiver.core_closed_gate_rectangles().collect::<Vec<_>>(),
            expected
        );
        assert!(receiver.mount_core_a_onward_closed_preview(&map).is_err());
        receiver.recovery = Recovery::Absent {
            ticks: 1,
            spawn: [572, -16],
            fell: true,
        };
        let (_, event) = receiver
            .step_with_lifecycle(
                &map,
                RoomInput::from_code(b'0').unwrap(),
                GripInput::default(),
            )
            .unwrap();
        assert_eq!(event, LifecycleEvent::Spawned);
        assert!(receiver.core_a_onward_closed);
        assert_eq!(
            receiver.core_closed_gate_rectangles().collect::<Vec<_>>(),
            expected
        );
        assert!(receiver
            .collision
            .blocks_standing(CollisionProbe::Horizontal, 37, 64));
    }
}

#[cfg(test)]
mod resort_c_preview_tests {
    use super::*;
    use std::borrow::Cow;

    #[test]
    fn resort_c_dust_mount_keeps_its_room_and_survives_respawn() {
        let node = |name, attributes, children| Node {
            name,
            attributes,
            children,
        };
        let room = |name, y| {
            node(
                "level",
                vec![
                    ("name", Value::Text(Cow::Borrowed(name))),
                    ("x", Value::Int(0)),
                    ("y", Value::Int(y)),
                    ("width", Value::Byte(80)),
                    ("height", Value::Byte(80)),
                ],
                vec![node(
                    "entities",
                    vec![],
                    vec![
                        node(
                            "player",
                            vec![("x", Value::Byte(20)), ("y", Value::Byte(40))],
                            vec![],
                        ),
                        node(
                            "spinner",
                            vec![("x", Value::Byte(20)), ("y", Value::Byte(34))],
                            vec![],
                        ),
                    ],
                )],
            )
        };
        let mut map = Map {
            name: "3X-CelestialResort",
            root: node(
                "Map",
                vec![],
                vec![node(
                    "levels",
                    vec![],
                    vec![room("lvl_00", 0), room("lvl_01", -80)],
                )],
            ),
        };
        let actor = NormalLocomotion {
            horizontal: PixelAxis::new(20),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(40), 0.0),
        };
        let mut source = RoomRun::load(&map, "lvl_00", actor).unwrap();
        assert!(source.mount_resort_c_preview_dust(&map).is_err());
        source.enable_ordinary_dash();
        map.name = "3H-CelestialResort";
        assert!(source.mount_resort_c_preview_dust(&map).is_err());
        map.name = "3X-CelestialResort";
        source.mount_resort_c_preview_dust(&map).unwrap();
        assert!(source.mount_resort_c_preview_dust(&map).is_err());
        assert_eq!(
            source.resort_dust_centers().collect::<Vec<_>>(),
            [[20., 34.]]
        );
        assert!(source.resort_locks.is_none());
        assert_eq!(
            source.resort_c_dust_markers().collect::<Vec<_>>(),
            [[14, 28, 26, 40]]
        );
        source.recovery = Recovery::Absent {
            ticks: 1,
            spawn: [20, 40],
            fell: false,
        };
        let (_, phase) = source
            .step_with_dash_buttons_lifecycle(
                &map,
                RoomInput::from_code(b'0').unwrap(),
                GripInput::default(),
                DashButtons::default(),
            )
            .unwrap();
        assert_eq!(phase, LifecycleEvent::Spawned);
        assert!(source.resort_c_preview_dust);
        assert!(source.resort_locks.is_none());
        assert_eq!(
            source.resort_dust_centers().collect::<Vec<_>>(),
            [[20., 34.]]
        );

        let mut receiver = RoomRun::load(
            &map,
            "lvl_01",
            NormalLocomotion {
                vertical: NormalVertical::new(PixelAxis::new(-10), 0.0),
                ..actor
            },
        )
        .unwrap();
        receiver.enable_ordinary_dash();
        assert!(receiver.mount_resort_c_preview_dust(&map).is_err());
        receiver.up_handoff = Some(UpHandoff {
            target_y: -5,
            remaining: 40,
        });
        receiver.mount_resort_c_preview_dust(&map).unwrap();
        assert!(receiver.resort_locks.is_none());
        assert_eq!(
            receiver.resort_dust_centers().collect::<Vec<_>>(),
            [[20., -46.]]
        );
        assert_eq!(receiver.up_handoff.unwrap().remaining, 40);
        assert!(receiver.mount_resort_c_first_shelf(&map).is_err());
        assert!(!receiver.resort_c_first_shelf);
        let room = &mut map.root.children[0].children[1];
        room.attributes
            .iter_mut()
            .find(|(k, _)| *k == "width")
            .unwrap()
            .1 = Value::Byte(160);
        let mut receiver = RoomRun::load(
            &map,
            "lvl_01",
            NormalLocomotion {
                vertical: NormalVertical::new(PixelAxis::new(-10), 0.0),
                ..actor
            },
        )
        .unwrap();
        receiver.enable_ordinary_dash();
        receiver.up_handoff = Some(UpHandoff {
            target_y: -5,
            remaining: 40,
        });
        receiver.mount_resort_c_preview_dust(&map).unwrap();
        let shelf = |x| {
            node(
                "sinkingPlatform",
                vec![
                    ("id", Value::Byte(24)),
                    ("x", Value::Byte(x)),
                    ("y", Value::Byte(64)),
                    ("width", Value::Byte(32)),
                ],
                vec![],
            )
        };
        map.root.children[0].children[1].children[0]
            .children
            .push(shelf(87));
        assert!(receiver.mount_resort_c_first_shelf(&map).is_err());
        let entities = &mut map.root.children[0].children[1].children[0].children;
        *entities.last_mut().unwrap() = shelf(88);
        entities.push(shelf(130));
        assert!(receiver.mount_resort_c_first_shelf(&map).is_err());
        map.root.children[0].children[1].children[0].children.pop();
        assert!(!receiver.resort_c_first_shelf);
        assert!(receiver.resort_shelves.is_empty());
        receiver.mount_resort_c_first_shelf(&map).unwrap();
        assert!(receiver.resort_c_first_shelf);
        assert_eq!(receiver.resort_shelves.len(), 1);
        assert!(receiver.mount_resort_c_first_shelf(&map).is_err());
    }
}
