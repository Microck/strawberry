//! Room-scoped Mirror Temple switches, gate collision, and persistence.

use super::{
    Bounds, ClimbMotion, Direction, GripInput, LifecycleEvent, RoomInput, RoomRun, RoomTick,
    REFERENCE_DT,
};
use crate::{
    dash::{DashTick, OrdinaryDash},
    locomotion::{CollisionProbe, LocomotionTick, NormalLocomotion},
    map::{Map, Node, Value},
    movement::PixelAxis,
    room_collision::{coord, RoomCollision, SolidRect},
    story,
    terrain::TerrainError,
    vertical::NormalVertical,
};

const OPEN_TICKS: u8 = 23;

const VOID_STEERING_TICK: u16 = 510;
const SEEKER_HALF: i32 = 5;

const PARKED_HALF_WIDTH: i64 = 4;
const PARKED_HEIGHT: i64 = 11;
const HOMING_RADIUS: f32 = 50.0;
const HOMING_START_SPEED: f32 = 400.0;
const HOMING_BRAKE: f32 = 800.0;
const VOID_RETURN_TICKS: u8 = 151;
const VOID_WAKE_TICKS: u8 = 190;

const DESCENT_ENTRY_DEPTH: i32 = 180;
const DESCENT_RECOVERY_UPDATES: u8 = 60;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TempleDescent {
    Watching,
    Falling,
    Landed(u8),
}

fn descent_velocity(from: f32, goal: f32, rate: f32) -> f32 {
    let step = rate * REFERENCE_DT;
    if from < goal {
        (from + step).min(goal)
    } else {
        (from - step).max(goal)
    }
}

enum SeekerHandoff {
    Steering,
    Homing { direction: [f32; 2], speed: f32 },
    Contact,
    AwaitingTransition(u8),
}

fn seeker_overlaps_parked(seeker: [i32; 2], parked: [i32; 2]) -> bool {
    let dx = i64::from(seeker[0]) - i64::from(parked[0]);
    let dy = i64::from(seeker[1]) - i64::from(parked[1]);
    let half = i64::from(SEEKER_HALF);
    dx.abs() < half + PARKED_HALF_WIDTH && (-PARKED_HEIGHT - half < dy && dy < half)
}

// The original sets the next update's rate from the settled whole-pixel
// centers. At the beginning of a seeker step these are still the previous
// update's positions. Keep the time change local to this preview actor.
fn seeker_step_delta(seeker: [i32; 2], parked: [i32; 2]) -> f32 {
    let dx = (i64::from(seeker[0]) - i64::from(parked[0])) as f32;
    let dy = (i64::from(seeker[1]) - i64::from(parked[1])) as f32;
    let distance = (dx * dx + dy * dy).sqrt();
    let rate = 0.5 + 0.5 * ((distance - 60.0) / 160.0).clamp(0.0, 1.0);
    REFERENCE_DT * rate
}

const CRACK_PAUSE_TICKS: u8 = 9;
const CRACK_REBOUND_TICKS: u8 = 18;

struct CrackRebound {
    direction: f32,
    age: u8,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SeekerDash {
    Unused,
    Free,
    Contact,
}

pub(super) struct TempleVoid {
    age: u16,
    x: PixelAxis,
    y: PixelAxis,
    speed: [f32; 2],
    dash: SeekerDash,
    cracks: Vec<SolidRect>,
    rebound: Option<CrackRebound>,
    handoff: SeekerHandoff,
}

impl TempleVoid {
    fn load(room: &Node<'_>, bounds: Bounds) -> Result<Self, TerrainError> {
        const BAD: TerrainError = TerrainError("void needs one valid player seeker marker");
        let entities = room
            .children
            .iter()
            .filter(|node| node.name == "entities")
            .flat_map(|group| &group.children);
        let mut markers = entities.clone().filter(|node| node.name == "playerSeeker");
        let marker = markers.next().ok_or(BAD)?;
        let x = coord(marker, "x")
            .and_then(|x| bounds.left.checked_add(x))
            .ok_or(BAD)?;
        let y = coord(marker, "y")
            .and_then(|y| bounds.top.checked_add(y))
            .ok_or(BAD)?;
        if markers.next().is_some() || Self::local_hull(bounds, x, y).is_none() {
            return Err(BAD);
        }
        const BAD_CRACK: TerrainError = TerrainError("invalid void cracked block geometry");
        let cracks = entities
            .filter(|node| node.name == "templeCrackedBlock")
            .map(|node| {
                let left = coord(node, "x").ok_or(BAD_CRACK)?;
                let top = coord(node, "y").ok_or(BAD_CRACK)?;
                let right = coord(node, "width")
                    .filter(|&w| w > 0)
                    .and_then(|w| left.checked_add(w))
                    .ok_or(BAD_CRACK)?;
                let bottom = coord(node, "height")
                    .filter(|&h| h > 0)
                    .and_then(|h| top.checked_add(h))
                    .ok_or(BAD_CRACK)?;
                Ok(SolidRect {
                    left,
                    top,
                    right,
                    bottom,
                })
            })
            .collect::<Result<_, TerrainError>>()?;
        Ok(Self {
            age: 0,
            x: PixelAxis::new(x),
            y: PixelAxis::new(y),
            speed: [0.0; 2],
            dash: SeekerDash::Unused,
            cracks,
            rebound: None,
            handoff: SeekerHandoff::Steering,
        })
    }

    fn local_hull(bounds: Bounds, x: i32, y: i32) -> Option<SolidRect> {
        let x = x.checked_sub(bounds.left)?;
        let y = y.checked_sub(bounds.top)?;
        let rect = SolidRect {
            left: x.checked_sub(SEEKER_HALF)?,
            top: y.checked_sub(SEEKER_HALF)?,
            right: x.checked_add(SEEKER_HALF)?,
            bottom: y.checked_add(SEEKER_HALF)?,
        };
        (rect.left >= 0
            && rect.top >= 0
            && rect.right <= bounds.right.checked_sub(bounds.left)?
            && rect.bottom <= bounds.bottom.checked_sub(bounds.top)?)
        .then_some(rect)
    }

    fn active(&self) -> bool {
        self.age >= VOID_STEERING_TICK
    }

    fn advance(
        &mut self,
        input: RoomInput,
        grip: GripInput,
        dash_pressed: bool,
        parked: [i32; 2],
        bounds: Bounds,
        collision: &RoomCollision,
    ) -> Option<[bool; 2]> {
        self.age = (self.age + 1).min(VOID_STEERING_TICK);
        if !self.active() {
            return Some([false; 2]);
        }

        if let Some(elapsed) = match self.handoff {
            SeekerHandoff::Contact => Some(0),
            SeekerHandoff::AwaitingTransition(elapsed) => Some(elapsed),
            _ => None,
        } {
            self.handoff = SeekerHandoff::AwaitingTransition((elapsed + 1).min(VOID_RETURN_TICKS));
            self.speed = [0.0; 2];
            return Some([false; 2]);
        }

        let center = [self.x.position(), self.y.position()];
        let dt = seeker_step_delta(center, parked);
        if matches!(self.handoff, SeekerHandoff::Steering) && self.rebound.is_none() {
            let dx = (i64::from(parked[0]) - i64::from(center[0])) as f32;
            let dy = (i64::from(parked[1]) - i64::from(center[1])) as f32;
            // A short probe homes while the exact center is still outside
            // 50 px, so test the settled whole pixels, not the axis carry.
            if dx * dx + dy * dy < HOMING_RADIUS * HOMING_RADIUS {
                // Commit to one approach toward the parked standing hull's
                // center. The measured walk, dash edge and contrary steering
                // all follow the same motion up to first contact.
                let mut direction = [dx, dy - PARKED_HEIGHT as f32 * 0.5];
                let length = (direction[0] * direction[0] + direction[1] * direction[1]).sqrt();
                direction = direction.map(|d| d * (1.0 / length));
                self.handoff = SeekerHandoff::Homing {
                    direction,
                    speed: HOMING_START_SPEED,
                };
            }
        }
        let homing = matches!(self.handoff, SeekerHandoff::Homing { .. });
        let mut direction = [
            match input.direction {
                Direction::Left => -1.0,
                Direction::Neutral => 0.0,
                Direction::Right => 1.0,
            },
            match grip.motion {
                ClimbMotion::Up => -1.0,
                ClimbMotion::Hold => 0.0,
                ClimbMotion::Down => 1.0,
            },
        ];
        if direction.iter().all(|d| *d != 0.0) {
            for axis in &mut direction {
                *axis *= std::f32::consts::FRAC_1_SQRT_2;
            }
        }
        let [steer_x, steer_y] = direction;
        let speed_x = self.speed[0];
        // Check the speed from the previous update, before this tick's
        // decay. The original accepts a free repeat at +19, not +18.
        // A powered contact is separate. Only a completed cracked-block
        // rebound restores the measured free-dash eligibility.
        let can_dash = match self.dash {
            SeekerDash::Unused => true,
            SeekerDash::Free => speed_x.abs() <= 160.0,
            SeekerDash::Contact => false,
        };
        let rebounding = self.rebound.is_some();
        if let SeekerHandoff::Homing { direction, speed } = &mut self.handoff {
            *speed = (*speed - HOMING_BRAKE * dt).max(0.0);
            self.speed = direction.map(|d| d * *speed);
        } else if let Some(rebound) = &mut self.rebound {
            let age = rebound.age;
            rebound.age += 1;
            if age < CRACK_PAUSE_TICKS {
                return Some([false; 2]);
            }
            if age == CRACK_PAUSE_TICKS {
                self.speed = [rebound.direction * 320.0, 0.0];
            }
            self.speed[0] = self.speed[0].signum() * (self.speed[0].abs() - 800.0 * dt).max(0.0);
            if rebound.age == CRACK_PAUSE_TICKS + CRACK_REBOUND_TICKS {
                self.rebound = None;
                self.dash = SeekerDash::Free;
            }
        } else if dash_pressed && can_dash && steer_x != 0.0 && steer_y == 0.0 {
            self.dash = SeekerDash::Free;
            self.speed = [steer_x * 400.0, 0.0];
        } else if speed_x.abs() > 160.0 {
            self.speed[0] -= speed_x.signum() * (800.0 * dt);
        } else if speed_x.abs() > 120.0 {
            // A dash has a short overspeed transition. Held input
            // still adds steering; neutral input adds the ordinary braking.
            self.speed[0] += steer_x * (600.0 * dt);
            self.speed[0] -= speed_x.signum() * (700.0 * dt);
            if steer_x == 0.0 {
                self.speed[0] -= speed_x.signum() * (400.0 * dt);
            } else if steer_x.signum() != speed_x.signum() {
                // Reversing during this transition reaches the ordinary
                // speed cap before steering can reduce it any further.
                self.speed[0] = speed_x.signum() * self.speed[0].abs().max(120.0);
            }
        } else {
            for (speed, d) in self.speed.iter_mut().zip(direction) {
                *speed += d * (600.0 * dt);
            }
            let length = self.speed[0].hypot(self.speed[1]);
            if length > 120.0 {
                self.speed = self.speed.map(|v| v * (120.0 / length));
            }
            for (speed, d) in self.speed.iter_mut().zip(direction) {
                if d == 0.0 {
                    *speed = speed.signum() * (speed.abs() - 400.0 * dt).max(0.0);
                }
            }
        }

        // A terrain hit takes priority over an overlapping breakable. The
        // parked player does not share the seeker's centered collision hull.
        let crack_at = |hull: SolidRect, cracks: &[SolidRect]| {
            cracks
                .iter()
                .position(|rect| rect.overlaps(hull.left, hull.top, hull.right, hull.bottom))
        };
        let mut hit_crack = None;
        let y = self.y.position();
        let dx = self.x.advance_until_blocked(self.speed[0] * dt, |x| {
            let Some(hull) = Self::local_hull(bounds, x, y) else {
                return true;
            };
            if collision.solid_overlaps(hull) {
                return true;
            }
            hit_crack = crack_at(hull, &self.cracks);
            hit_crack.is_some()
        })?;
        let powered =
            !homing && !rebounding && self.dash == SeekerDash::Free && self.speed[0].abs() > 160.0;
        if dx.blocked && powered {
            self.dash = SeekerDash::Contact;
        }
        if let Some(index) = hit_crack.filter(|_| powered) {
            self.cracks.remove(index);
            self.rebound = Some(CrackRebound {
                direction: -self.speed[0].signum(),
                age: 0,
            });
            self.speed = [0.0; 2];
            return Some([true, false]);
        }
        let x = self.x.position();
        let dy = self.y.advance_until_blocked(self.speed[1] * dt, |y| {
            Self::local_hull(bounds, x, y).is_none_or(|hull| {
                collision.solid_overlaps(hull) || crack_at(hull, &self.cracks).is_some()
            })
        })?;
        for (speed, hit) in self.speed.iter_mut().zip([dx.blocked, dy.blocked]) {
            if hit {
                *speed = 0.0;
            }
        }
        if homing && seeker_overlaps_parked([self.x.position(), self.y.position()], parked) {
            // Contact starts the scripted room return, not an ordinary death.
            self.handoff = SeekerHandoff::Contact;
        }
        Some([dx.blocked, dy.blocked])
    }
}

// Slots 0 and 1 belong to the switch and its paired gate. b-00 also
// uses the independent west gate in slot 2.
const RETURN_GATE_SLOT: usize = 2;
pub(super) const B09_CLOSED_GATE_SLOT: usize = 0;

fn is_close_behind(entity: &Node<'_>) -> bool {
    entity.attributes.iter().any(|(key, value)| {
        *key == "type" && matches!(value, Value::Text(value) if value == "CloseBehindPlayer")
    })
}

fn floor_switch_slot(room: &str) -> Option<usize> {
    match room {
        "lvl_a-08" => Some(0),
        "lvl_b-00" => Some(1),
        _ => None,
    }
}

/// The independently measured closed lower b-09 gate. Its ceiling
/// switch and non-persistent opening are modeled separately.
pub(super) fn load_b09_closed_gate(room: &Node<'_>) -> Option<SolidRect> {
    let gate = room
        .children
        .iter()
        .filter(|node| node.name == "entities")
        .flat_map(|group| &group.children)
        .find(|node| {
            node.name == "templeGate"
                && coord(node, "x") == Some(264)
                && coord(node, "y") == Some(104)
                && coord(node, "height") == Some(40)
                && node.attributes.iter().any(|(key, value)| {
                    *key == "type" && matches!(value, Value::Text(kind) if kind == "NearestSwitch")
                })
        })?;
    let left = coord(gate, "x")?;
    let top = coord(gate, "y")?;
    Some(SolidRect {
        left,
        top,
        right: left + 8,
        bottom: top + 40,
    })
}

pub(super) struct TemplePassage {
    switch: SolidRect,
    gate: SolidRect,
    opened_after: Option<u8>,
}

impl TemplePassage {
    pub(super) fn load(room: &Node<'_>) -> Result<Option<Self>, TerrainError> {
        Self::load_oriented(room, false)
    }

    pub(super) fn load_floor(room: &Node<'_>) -> Result<Option<Self>, TerrainError> {
        Self::load_oriented(room, true)
    }

    pub(super) fn load_b09(room: &Node<'_>) -> Option<Self> {
        let gate = load_b09_closed_gate(room)?;
        let node =
            room.children
                .iter()
                .filter(|node| node.name == "entities")
                .flat_map(|group| &group.children)
                .find(|node| {
                    node.name == "dashSwitchV"
                        && coord(node, "x") == Some(280)
                        && coord(node, "y") == Some(16)
                        && node
                            .attributes
                            .iter()
                            .any(|(key, value)| *key == "ceiling" && *value == Value::Bool(true))
                        && node.attributes.iter().any(|(key, value)| {
                            *key == "persistent" && *value == Value::Bool(false)
                        })
                })?;
        let left = coord(node, "x")?;
        let top = coord(node, "y")?;
        Some(Self {
            switch: SolidRect {
                left,
                top,
                right: left + 16,
                bottom: top + 8,
            },
            gate,
            opened_after: None,
        })
    }

    fn load_oriented(room: &Node<'_>, floor: bool) -> Result<Option<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid Mirror Temple passage switch or gate");
        let entities = room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|group| &group.children);
        let switch_kind = if floor { "dashSwitchV" } else { "dashSwitchH" };
        let mut switches = entities.clone().filter(|entity| entity.name == switch_kind);
        let mut gates =
            entities.filter(|entity| entity.name == "templeGate" && !is_close_behind(entity));
        let (switch, gate) = match (switches.next(), gates.next()) {
            (Some(switch), Some(gate)) => (switch, gate),
            (None, None) => return Ok(None),
            _ => return Err(BAD),
        };
        let flag = |node: &Node<'_>, name, value| {
            node.attributes
                .iter()
                .any(|(k, v)| *k == name && *v == Value::Bool(value))
        };
        if switches.next().is_some()
            || gates.next().is_some()
            || !flag(switch, if floor { "ceiling" } else { "leftSide" }, false)
            || !flag(switch, "persistent", true)
            || !gate.attributes.iter().any(|(k, v)| {
                *k == "type" && matches!(v, Value::Text(kind) if kind == "NearestSwitch")
            })
        {
            return Err(BAD);
        }
        let rect = |node, width: i32, height: i32| {
            let left = coord(node, "x").ok_or(BAD)?;
            let top = coord(node, "y").ok_or(BAD)?;
            Ok(SolidRect {
                left,
                top,
                right: left.checked_add(width).ok_or(BAD)?,
                bottom: top.checked_add(height).ok_or(BAD)?,
            })
        };
        Ok(Some(Self {
            switch: if floor {
                rect(switch, 16, 8)?
            } else {
                rect(switch, 8, 16)?
            },
            gate: rect(
                gate,
                8,
                coord(gate, "height")
                    .filter(|h| (1..=256).contains(h))
                    .ok_or(BAD)?,
            )?,
            opened_after: None,
        }))
    }

    pub(super) fn solids(&self) -> [Option<SolidRect>; 2] {
        [
            (self.opened_after.is_none()).then_some(self.switch),
            (self.opened_after != Some(0)).then_some(self.gate),
        ]
    }

    pub(super) fn b09_solids(&self) -> [Option<SolidRect>; 2] {
        let [switch, gate] = self.solids();
        [gate, switch]
    }
}

/// A b-16 floor button has no paired gate and is local to this room load.
pub(super) struct TempleFloorButton {
    rest: SolidRect,
    pressed: bool,
    weight: f32,
    weight_speed: f32,
}

impl TempleFloorButton {
    pub(super) fn load_b16(room: &Node<'_>, x: i32) -> Option<Self> {
        room.children
            .iter()
            .filter(|node| node.name == "entities")
            .flat_map(|group| &group.children)
            .any(|entity| {
                entity.name == "dashSwitchV"
                    && coord(entity, "x") == Some(x)
                    && coord(entity, "y") == Some(128)
                    && ["ceiling", "persistent"].into_iter().all(|flag| {
                        entity
                            .attributes
                            .iter()
                            .any(|(key, value)| *key == flag && *value == Value::Bool(false))
                    })
            })
            .then_some(Self {
                rest: SolidRect {
                    left: x,
                    top: 128,
                    right: x + 16,
                    bottom: 136,
                },
                pressed: false,
                weight: 0.0,
                weight_speed: 0.0,
            })
    }

    fn advance_weight(&mut self, riding: bool) {
        let acceleration = 200.0 * REFERENCE_DT;
        if riding {
            self.weight_speed = self.weight_speed.max(0.0) + acceleration;
            self.weight = (self.weight + self.weight_speed * REFERENCE_DT).min(2.0);
            if self.weight == 2.0 {
                self.weight_speed = 0.0;
            }
        } else {
            self.weight_speed = self.weight_speed.min(0.0) - acceleration;
            self.weight = (self.weight + self.weight_speed * REFERENCE_DT).max(0.0);
            if self.weight == 0.0 {
                self.weight_speed = 0.0;
            }
        }
    }

    pub(super) fn marker(&self) -> SolidRect {
        let shift = self.weight.round_ties_even() as i32;
        SolidRect {
            top: self.rest.top + if self.pressed { 6 } else { shift },
            bottom: self.rest.bottom + if self.pressed { 0 } else { shift },
            ..self.rest
        }
    }
}

const B16_CURTAIN_SLOT: usize = 2;
const B16_CURTAIN_DELAY: u8 = 54;

const MIRROR_WALK_SPEED: f32 = 64.0;
const MIRROR_WALK_ACCELERATION: f32 = 1000.0;
const MIRROR_SIDE_OFFSET: i32 = 16;
const MIRROR_DEPARTURE_OFFSET: i32 = 12;
const MIRROR_DRIFT_TICKS: u16 = 401;
const MIRROR_PULL_TICKS: u16 = 29;

#[derive(Clone, Copy, PartialEq, Eq)]
enum MirrorTurn {
    West,
    East,
    Center,
    Departure,
}

impl MirrorTurn {
    fn offset(self) -> i32 {
        match self {
            Self::West => -MIRROR_SIDE_OFFSET,
            Self::East => MIRROR_SIDE_OFFSET,
            Self::Center => 0,
            Self::Departure => MIRROR_DEPARTURE_OFFSET,
        }
    }

    fn direction(self) -> i8 {
        if matches!(self, Self::East | Self::Departure) {
            1
        } else {
            -1
        }
    }

    fn after(self) -> MirrorLead {
        match self {
            Self::West => MirrorLead::Pause(Self::East, 33),
            Self::East => MirrorLead::Pause(Self::Center, 34),
            Self::Center => MirrorLead::Pause(Self::Departure, 86),
            Self::Departure => MirrorLead::DriftWait(32),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MirrorLead {
    Waiting,
    First,
    Walking,
    Pause(MirrorTurn, u8),
    Turning(MirrorTurn),
    DriftWait(u16),
    Drifting(u16),
    PullWait(u16),
    Pulling(u16),
    VoidWait(u16),
    VoidReady,
}

/// The B-16 mirror curtain is dormant until both local floor buttons
/// have been pressed and the measured collision delay has elapsed.
pub(super) struct TempleMirrorCurtain {
    rect: SolidRect,
    paired_ticks: u8,
    lead: MirrorLead,
    turn_anchor: Option<PixelAxis>,
    motion_anchor: Option<[PixelAxis; 2]>,
}

impl TempleMirrorCurtain {
    pub(super) fn load_b16(room: &Node<'_>) -> Option<Self> {
        let marker = room
            .children
            .iter()
            .filter(|node| node.name == "entities")
            .flat_map(|group| &group.children)
            .find(|entity| {
                entity.name == "templeMirrorPortal"
                    && coord(entity, "x") == Some(160)
                    && coord(entity, "y") == Some(83)
            })?;
        let x = coord(marker, "x")?;
        let top = coord(marker, "y")? + 33;
        Some(Self {
            rect: SolidRect {
                left: x - 70,
                top,
                right: x + 70,
                bottom: top + 12,
            },
            paired_ticks: 0,
            lead: MirrorLead::Waiting,
            turn_anchor: None,
            motion_anchor: None,
        })
    }
}

fn shifted_axis(origin: PixelAxis, offset: f64) -> Option<PixelAxis> {
    let distance = f64::from(origin.remainder()) + offset;
    let whole = distance.round_ties_even() as i32;
    PixelAxis::from_snapshot(
        origin.position().checked_add(whole)?,
        (distance - f64::from(whole)) as f32,
    )
}

fn mirror_drift(tick: u16) -> [f64; 2] {
    // Measured per-update translation, independent of the grounded walk speed.
    let n = f64::from(tick);
    let triangle = n * (n - 1.0) / 2.0;
    [n / 6.0 - triangle / 2400.0, -triangle / 4000.0]
}

fn mirror_pull(tick: u16) -> [f64; 2] {
    // The local pull stops one update short of the end of its easing curve.
    let eased = (1.0 - (std::f64::consts::PI * f64::from(tick) / 30.0).cos()) / 2.0;
    [-46.0 * eased, -5.0 * eased]
}

fn translate_mirror_actor(
    actor: &mut NormalLocomotion,
    anchor: [PixelAxis; 2],
    offset: [f64; 2],
) -> Option<()> {
    actor.horizontal = shifted_axis(anchor[0], offset[0])?;
    actor.vertical.axis = shifted_axis(anchor[1], offset[1])?;
    Some(())
}

impl RoomRun {
    /// Temple gates and switches, with world-space rectangles.
    pub fn temple_passage_markers(&self) -> impl Iterator<Item = [i64; 4]> + '_ {
        let [x, y] = [i64::from(self.bounds.left), i64::from(self.bounds.top)];
        self.collision
            .temple_passage_solids
            .iter()
            .flatten()
            .copied()
            .chain(
                self.temple_b16_floor_switches
                    .iter()
                    .flatten()
                    .filter(|s| s.pressed)
                    .map(TempleFloorButton::marker),
            )
            .map(move |rect| {
                [
                    x + i64::from(rect.left),
                    y + i64::from(rect.top),
                    x + i64::from(rect.right),
                    y + i64::from(rect.bottom),
                ]
            })
    }

    pub(super) fn press_temple_gate_switch(&mut self) -> bool {
        if self.name != "lvl_a-00" {
            return false;
        }
        let Some(gate) = &mut self.temple_gate else {
            return false;
        };
        let Some(x) = self
            .actor
            .horizontal
            .position()
            .checked_sub(self.bounds.left)
        else {
            return false;
        };
        let Some(y) = self
            .actor
            .vertical
            .axis
            .position()
            .checked_sub(self.bounds.top)
        else {
            return false;
        };
        let height = if self.grip.crouched { 6 } else { 11 };
        if gate.opened_after.is_some()
            || x.checked_add(4) != Some(gate.switch.left)
            || y <= gate.switch.top
            || y.saturating_sub(height) >= gate.switch.bottom
        {
            return false;
        }
        gate.opened_after = Some(OPEN_TICKS);
        self.temple_switch_pressed = true;
        self.collision.temple_passage_solids[..2].copy_from_slice(&gate.solids());
        true
    }

    pub(super) fn press_temple_floor_switch(&mut self, actor: NormalLocomotion) {
        let Some(slot) = floor_switch_slot(&self.name) else {
            return;
        };
        let Some(gate) = &mut self.temple_gate else {
            return;
        };
        let x = i64::from(actor.horizontal.position()) - i64::from(self.bounds.left);
        let y = i64::from(actor.vertical.axis.position()) - i64::from(self.bounds.top);
        if gate.opened_after.is_none()
            && y == i64::from(gate.switch.top)
            && x + 4 > i64::from(gate.switch.left)
            && x - 4 < i64::from(gate.switch.right)
        {
            gate.opened_after = Some(OPEN_TICKS);
            self.temple_floor_pressed[slot] = true;
            self.collision.temple_passage_solids[..2].copy_from_slice(&gate.solids());
        }
    }

    pub(super) fn advance_b16_curtain(&mut self) {
        let Some(curtain) = &mut self.temple_b16_curtain else {
            return;
        };
        if !self
            .temple_b16_floor_switches
            .iter()
            .all(|slot| slot.as_ref().is_some_and(|button| button.pressed))
            || curtain.paired_ticks == B16_CURTAIN_DELAY
        {
            return;
        }
        curtain.paired_ticks += 1;
        if curtain.paired_ticks == B16_CURTAIN_DELAY {
            self.collision.temple_passage_solids[B16_CURTAIN_SLOT] = Some(curtain.rect);
        }
    }

    pub(super) fn mirror_b16_scene_locked(&self) -> bool {
        self.temple_b16_curtain
            .as_ref()
            .is_some_and(|curtain| curtain.lead != MirrorLead::Waiting)
    }

    pub(super) fn observe_b16_scene_entry(&mut self, before: NormalLocomotion) {
        let Some(curtain) = &mut self.temple_b16_curtain else {
            return;
        };
        let Some((x, y)) = self
            .actor
            .horizontal
            .position()
            .checked_sub(self.bounds.left)
            .zip(
                self.actor
                    .vertical
                    .axis
                    .position()
                    .checked_sub(self.bounds.top),
            )
        else {
            return;
        };
        let edge = curtain.rect.right - 8;
        // The measured grounded east approach enters at the curtain lip.
        // Airborne entry and the rest of the sequence have separate coverage.
        if curtain.lead != MirrorLead::Waiting
            || curtain.paired_ticks != B16_CURTAIN_DELAY
            || before
                .horizontal
                .position()
                .checked_sub(self.bounds.left)
                .is_none_or(|x| x <= edge)
            || x > edge
            || !curtain.rect.supports(x, y)
            || self.grip.crouched
            || self.actor.horizontal_speed >= 0.0
            || self.actor.vertical.speed != 0.0
        {
            return;
        }
        curtain.lead = MirrorLead::First;
        self.grip.current = None;
        self.grip.facing = -1;
        self.jump_buffer = self.jump_buffer.map(|_| 0.0);
        if let Some(dash) = self.ordinary_dash.as_mut() {
            dash.active = None;
            dash.button_buffer = 0.0;
        }
    }

    pub(super) fn step_b16_scene_lead(&mut self, input: RoomInput) -> Option<RoomTick> {
        let curtain = self.temple_b16_curtain.as_mut()?;
        let mut actor = self.actor;
        let y = self.bounds.top;
        let x = self.bounds.left;
        let center = x.checked_add((curtain.rect.left + curtain.rect.right) / 2)?;
        let collision = &self.collision;
        let blocks = |probe, xx: i32, yy: i32| {
            xx.checked_sub(x)
                .zip(yy.checked_sub(y))
                .is_none_or(|(xx, yy)| collision.blocks_posture(probe, xx, yy, false))
        };
        let grounded = actor
            .vertical
            .is_grounded(|y| blocks(CollisionProbe::Ground, actor.horizontal.position(), y))?;
        let speed_step = MIRROR_WALK_ACCELERATION * REFERENCE_DT;
        let (blocked_x, blocked_y) = match curtain.lead {
            MirrorLead::Waiting => return None,
            MirrorLead::First | MirrorLead::Walking => {
                if curtain.lead == MirrorLead::First {
                    // In the first dummy update, settle the carried speed
                    // before the walking command takes over for the next update.
                    story::settle(&mut actor, grounded, false, REFERENCE_DT);
                }
                let blocked = actor.integrate_velocity(REFERENCE_DT, blocks)?;
                if actor.horizontal.position() <= center {
                    actor.horizontal_speed = 0.0;
                    curtain.turn_anchor = Some(actor.horizontal);
                    curtain.lead = MirrorLead::Pause(MirrorTurn::West, 18);
                } else {
                    actor.horizontal_speed =
                        (actor.horizontal_speed - speed_step).max(-MIRROR_WALK_SPEED);
                    curtain.lead = MirrorLead::Walking;
                }
                blocked
            }
            MirrorLead::Pause(turn, remaining) => {
                if remaining > 1 {
                    curtain.lead = MirrorLead::Pause(turn, remaining - 1);
                } else {
                    // The cue chooses the next velocity after a stopped
                    // update; the first displacement is on the next tick.
                    let direction = turn.direction();
                    self.grip.facing = i32::from(direction);
                    actor.horizontal_speed = f32::from(direction) * speed_step;
                    curtain.lead = MirrorLead::Turning(turn);
                }
                (false, false)
            }
            MirrorLead::Turning(turn) => {
                let anchor = curtain.turn_anchor?;
                let target = anchor.position().checked_add(turn.offset())?;
                let direction = f32::from(turn.direction());
                let blocked = actor.integrate_velocity(REFERENCE_DT, blocks)?;
                let distance = (f64::from(target) + f64::from(anchor.remainder())
                    - f64::from(actor.horizontal.position())
                    - f64::from(actor.horizontal.remainder()))
                    * f64::from(direction);
                // The measured short walks stop within one pixel of their
                // authored stand positions, preserving the actor's carry.
                let stop_distance = if turn == MirrorTurn::Departure {
                    0.0
                } else {
                    1.0
                };
                if distance <= stop_distance {
                    actor.horizontal_speed = 0.0;
                    if turn == MirrorTurn::Departure {
                        curtain.motion_anchor = Some([actor.horizontal, actor.vertical.axis]);
                    }
                    curtain.lead = turn.after();
                } else {
                    actor.horizontal_speed = direction
                        * (actor.horizontal_speed.abs() + speed_step).min(MIRROR_WALK_SPEED);
                }
                blocked
            }
            MirrorLead::DriftWait(remaining) if remaining > 1 => {
                curtain.lead = MirrorLead::DriftWait(remaining - 1);
                (false, false)
            }
            MirrorLead::DriftWait(_) | MirrorLead::Drifting(_) => {
                let tick = match curtain.lead {
                    MirrorLead::Drifting(previous) => previous + 1,
                    _ => 1,
                };
                translate_mirror_actor(&mut actor, curtain.motion_anchor?, mirror_drift(tick))?;
                if tick == MIRROR_DRIFT_TICKS {
                    curtain.motion_anchor = Some([actor.horizontal, actor.vertical.axis]);
                    curtain.lead = MirrorLead::PullWait(33);
                } else {
                    curtain.lead = MirrorLead::Drifting(tick);
                }
                (false, false)
            }
            MirrorLead::PullWait(remaining) if remaining > 1 => {
                curtain.lead = MirrorLead::PullWait(remaining - 1);
                (false, false)
            }
            MirrorLead::PullWait(_) | MirrorLead::Pulling(_) => {
                let tick = match curtain.lead {
                    MirrorLead::Pulling(previous) => previous + 1,
                    _ => 1,
                };
                translate_mirror_actor(&mut actor, curtain.motion_anchor?, mirror_pull(tick))?;
                curtain.lead = if tick == MIRROR_PULL_TICKS {
                    MirrorLead::VoidWait(334)
                } else {
                    MirrorLead::Pulling(tick)
                };
                (false, false)
            }
            MirrorLead::VoidWait(remaining) => {
                curtain.lead = if remaining > 1 {
                    MirrorLead::VoidWait(remaining - 1)
                } else {
                    MirrorLead::VoidReady
                };
                (false, false)
            }
            MirrorLead::VoidReady => (false, false),
        };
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

    /// Re-enter the authored void room after the grounded mirror sequence.
    pub fn mirror_b16_void_room(&self, map: &Map<'_>) -> Result<Option<Self>, TerrainError> {
        if self
            .temple_b16_curtain
            .as_ref()
            .is_none_or(|curtain| curtain.lead != MirrorLead::VoidReady)
        {
            return Ok(None);
        }
        let name = "lvl_void";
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
        self.inherit_temple_story(&mut next);
        next.inherit_temple_gate(self);
        next.temple_void = Some(TempleVoid::load(Self::find_room(map, name)?, next.bounds)?);
        Ok(Some(next))
    }

    /// Begin the locked wake in the authored destination after the measured
    /// return interval. This does not play the wipes.
    pub fn mirror_void_return_room(&self, map: &Map<'_>) -> Result<Option<Self>, TerrainError> {
        if !self.temple_void.as_ref().is_some_and(|state| {
            matches!(
                state.handoff,
                SeekerHandoff::AwaitingTransition(VOID_RETURN_TICKS)
            )
        }) {
            return Ok(None);
        }
        let name = "lvl_c-00";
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
        self.inherit_temple_story(&mut next);
        next.inherit_temple_gate(self);
        next.temple_void_wake_age = Some(0);
        next.temple_descent = Some(TempleDescent::Watching);
        Ok(Some(next))
    }

    /// Return whether this locked update releases ordinary control on the
    /// next update. The release update itself does not move the actor.
    pub(super) fn advance_temple_void_wake(&mut self) -> Option<bool> {
        let age = self.temple_void_wake_age?;
        if age == VOID_WAKE_TICKS {
            self.temple_void_wake_age = None;
            return None;
        }
        let next = age + 1;
        self.temple_void_wake_age = Some(next);
        Some(next == VOID_WAKE_TICKS)
    }

    #[cfg(feature = "sdl2")]
    pub fn temple_void_wake_released(&self) -> bool {
        self.temple_void_wake_age == Some(VOID_WAKE_TICKS)
    }

    /// The shaft scene owns only the fall after the wake. Its boundary is
    /// sampled from the previous whole-pixel foot position, before input.
    pub(super) fn advance_temple_descent(
        &mut self,
        input: RoomInput,
    ) -> Result<Option<(RoomTick, LifecycleEvent)>, TerrainError> {
        let Some(phase) = self.temple_descent else {
            return Ok(None);
        };
        let mut actor = self.actor;
        let x = actor.horizontal.position();
        let y = actor.vertical.axis.position();
        let left = self.bounds.left;
        let top = self.bounds.top;
        let collision = &self.collision;
        let blocks = |probe, xx: i32, yy: i32| {
            xx.checked_sub(left)
                .zip(yy.checked_sub(top))
                .is_none_or(|(xx, yy)| collision.blocks_posture(probe, xx, yy, false))
        };
        const INVALID: TerrainError = TerrainError("invalid Temple shaft motion");
        let supported = blocks(CollisionProbe::Ground, x, y.checked_add(1).ok_or(INVALID)?);
        if phase == TempleDescent::Landed(DESCENT_RECOVERY_UPDATES) {
            self.temple_descent = None;
            return Ok(None);
        }
        if phase == TempleDescent::Watching
            && (supported
                || y.checked_sub(top)
                    .is_none_or(|depth| depth <= DESCENT_ENTRY_DEPTH))
        {
            return Ok(None);
        }

        let (phase, event, blocked) = match phase {
            TempleDescent::Watching | TempleDescent::Falling if !supported => {
                let center = left.checked_add(160).ok_or(INVALID)?;
                let error = i64::from(center) - i64::from(x);
                let steer = if error.abs() <= 4 {
                    0.0
                } else {
                    error.signum() as f32 * (90.0 * 0.6)
                };
                actor.horizontal_speed = descent_velocity(actor.horizontal_speed, steer, 325.0);
                actor.vertical.speed = descent_velocity(actor.vertical.speed, 320.0, 225.0);
                let blocked = actor
                    .integrate_velocity(REFERENCE_DT, blocks)
                    .ok_or(INVALID)?;
                (
                    Some(TempleDescent::Falling),
                    LifecycleEvent::Active,
                    blocked,
                )
            }
            TempleDescent::Watching | TempleDescent::Falling => {
                // Land on the queried room collider, not at a fixed Y.
                actor.horizontal_speed = 0.0;
                actor.vertical = NormalVertical::new(PixelAxis::new(y), 0.0);
                (
                    Some(TempleDescent::Landed(0)),
                    LifecycleEvent::Active,
                    (false, true),
                )
            }
            TempleDescent::Landed(age) if age + 1 == DESCENT_RECOVERY_UPDATES => (
                Some(TempleDescent::Landed(DESCENT_RECOVERY_UPDATES)),
                LifecycleEvent::ControlsReady,
                (false, false),
            ),
            TempleDescent::Landed(age) => (
                Some(TempleDescent::Landed(age + 1)),
                LifecycleEvent::Active,
                (false, false),
            ),
        };
        self.temple_descent = phase;
        self.actor = actor;
        self.previous_jump_held = input.jump_held;
        self.grip.current = None;
        self.grip.crouched = false;
        self.grip.facing = 1;
        self.jump_buffer = self.jump_buffer.map(|_| 0.0);
        if let Some(dash) = self.ordinary_dash.as_mut() {
            dash.active = None;
            dash.button_buffer = 0.0;
        }
        Ok(Some((
            RoomTick {
                motion: LocomotionTick {
                    before_move_grounded: supported,
                    jumped: false,
                    blocked_x: blocked.0,
                    blocked_y: blocked.1,
                },
                left_bounds: false,
                side_exit: None,
            },
            event,
        )))
    }

    #[cfg(feature = "sdl2")]
    pub fn temple_descent_released(&self) -> bool {
        self.temple_descent == Some(TempleDescent::Landed(DESCENT_RECOVERY_UPDATES))
    }

    #[cfg(feature = "sdl2")]
    pub fn temple_descent_facing(&self) -> Option<Direction> {
        matches!(
            self.temple_descent,
            Some(TempleDescent::Falling | TempleDescent::Landed(_))
        )
        .then_some(Direction::Right)
    }

    pub(super) fn step_temple_void(
        &mut self,
        input: RoomInput,
        grip: GripInput,
        dash_pressed: bool,
    ) -> Result<RoomTick, TerrainError> {
        let parked = [
            self.actor.horizontal.position(),
            self.actor.vertical.axis.position(),
        ];
        let [blocked_x, blocked_y] = self
            .temple_void
            .as_mut()
            .and_then(|state| {
                state.advance(
                    input,
                    grip,
                    dash_pressed,
                    parked,
                    self.bounds,
                    &self.collision,
                )
            })
            .ok_or(TerrainError("invalid void seeker movement"))?;
        self.previous_jump_held = input.jump_held;
        Ok(RoomTick {
            motion: LocomotionTick {
                before_move_grounded: false,
                jumped: false,
                blocked_x,
                blocked_y,
            },
            left_bounds: false,
            side_exit: None,
        })
    }

    /// Whole-pixel center of the separate seeker when its controls are active.
    #[cfg(feature = "sdl2")]
    pub fn temple_void_seeker_center(&self) -> Option<[i32; 2]> {
        let state = self.temple_void.as_ref().filter(|state| state.active())?;
        Some([state.x.position(), state.y.position()])
    }

    pub(super) fn advance_b16_floor_weight(&mut self) -> Option<()> {
        if self.temple_b16_floor_switches.iter().all(Option::is_none) {
            return Some(());
        }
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
        for (slot, switch) in self.temple_b16_floor_switches.iter_mut().enumerate() {
            let Some(switch) = switch.as_mut().filter(|s| !s.pressed) else {
                continue;
            };
            let before = switch.marker();
            // Sample contact after player movement, including the landing
            // and step-off updates. Carry the rider by the collider's whole
            // pixels; keep the fractional actor carry separate.
            let riding = self.actor.vertical.speed >= 0.0 && before.supports(x, y);
            switch.advance_weight(riding);
            let after = switch.marker();
            self.collision.temple_passage_solids[slot] = Some(after);
            if riding && before.top != after.top {
                self.actor
                    .vertical
                    .axis
                    .advance((after.top - before.top) as f32)?;
            }
        }
        Some(())
    }

    pub(super) fn press_b16_floor_switch(&mut self, actor: &mut NormalLocomotion, crouched: bool) {
        let Some((x, y)) = actor
            .horizontal
            .position()
            .checked_sub(self.bounds.left)
            .zip(actor.vertical.axis.position().checked_sub(self.bounds.top))
        else {
            return;
        };
        let Some((slot, switch)) = self
            .temple_b16_floor_switches
            .iter_mut()
            .enumerate()
            .find_map(|(slot, entry)| {
                entry
                    .as_mut()
                    .filter(|switch| {
                        !switch.pressed
                            && y == switch.marker().top
                            && i64::from(x) + 4 > i64::from(switch.rest.left)
                            && i64::from(x) - 4 < i64::from(switch.rest.right)
                    })
                    .map(|switch| (slot, switch))
            })
        else {
            return;
        };
        switch.pressed = true;
        self.collision.temple_passage_solids[slot] = None;
        // The unpaired switch yields on contact. Land on the backing floor
        // in that update, without snapping through other local collision.
        let mut drop = 0;
        for step in 1..=switch.rest.bottom - switch.rest.top {
            if self
                .collision
                .blocks_posture(CollisionProbe::Down, x, y + step, crouched)
            {
                break;
            }
            drop = step;
        }
        if drop != 0 {
            if let Some(world_y) = actor.vertical.axis.position().checked_add(drop) {
                actor.vertical.axis = PixelAxis::new(world_y);
            }
        }
    }

    pub(super) fn press_b09_ceiling_switch(&mut self, before_y: i32) {
        let Some(gate) = &mut self.temple_gate else {
            return;
        };
        let x = i64::from(self.actor.horizontal.position()) - i64::from(self.bounds.left);
        let y = i64::from(self.actor.vertical.axis.position()) - i64::from(self.bounds.top);
        let before_y = i64::from(before_y) - i64::from(self.bounds.top);
        let foot_at_contact = i64::from(gate.switch.bottom) + 11;
        // The measured red flight depresses the switch without consuming
        // its upward speed or raising any cross-room persistence flag.
        if gate.opened_after.is_none()
            && before_y > foot_at_contact
            && y == foot_at_contact
            && x + 4 > i64::from(gate.switch.left)
            && x - 4 < i64::from(gate.switch.right)
        {
            gate.opened_after = Some(OPEN_TICKS);
            self.collision.temple_passage_solids[..2].copy_from_slice(&gate.b09_solids());
        }
    }

    pub(super) fn advance_temple_gate(&mut self) {
        if let Some(gate) = &mut self.temple_gate {
            gate.opened_after = gate.opened_after.map(|ticks| ticks.saturating_sub(1));
            let solids = if self.temple_depths_b09 {
                gate.b09_solids()
            } else {
                gate.solids()
            };
            self.collision.temple_passage_solids[..2].copy_from_slice(&solids);
        }
        if let Some(gates) = &mut self.temple_ceiling {
            for pair in &mut gates.pairs {
                pair.opened_after = pair.opened_after.map(|ticks| ticks.saturating_sub(1));
            }
            gates.refresh(&mut self.collision.temple_passage_solids);
        }
    }

    pub(super) fn inherit_temple_gate(&mut self, previous: &RoomRun) {
        self.temple_switch_pressed = previous.temple_switch_pressed;
        self.temple_floor_pressed = previous.temple_floor_pressed;
        self.temple_ceiling_pressed = previous.temple_ceiling_pressed;
        if let Some(gates) = &mut self.temple_ceiling {
            for (i, pair) in gates.pairs.iter_mut().enumerate() {
                if let Some(pressed) = self.temple_ceiling_pressed.get(gates.first_slot + i) {
                    pair.opened_after = pressed.then_some(0);
                }
            }
            gates.refresh(&mut self.collision.temple_passage_solids);
        }
        if self.name == "lvl_a-00" && self.temple_switch_pressed
            || floor_switch_slot(&self.name).is_some_and(|slot| self.temple_floor_pressed[slot])
        {
            if let Some(gate) = &mut self.temple_gate {
                gate.opened_after = Some(0);
                self.collision.temple_passage_solids[..2].copy_from_slice(&gate.solids());
            }
        }
    }
}

/// A west entrance gate stays clear until the player has passed to its east.
pub(super) struct TempleBehindGate {
    solid: SolidRect,
    closure_x: i32,
    closed: bool,
}

impl TempleBehindGate {
    pub(super) fn load(room: &Node<'_>) -> Result<Option<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid Temple return gate");
        let mut candidates = room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|group| &group.children)
            .filter(|entity| entity.name == "templeGate" && is_close_behind(entity));
        let Some(gate) = candidates.next() else {
            return Ok(None);
        };
        if candidates.next().is_some() {
            return Err(BAD);
        }
        let left = coord(gate, "x").ok_or(BAD)?;
        let top = coord(gate, "y").ok_or(BAD)?;
        let height = coord(gate, "height")
            .filter(|h| (1..=256).contains(h))
            .ok_or(BAD)?;
        let right = left.checked_add(8).ok_or(BAD)?;
        let bottom = top.checked_add(height).ok_or(BAD)?;
        Ok(Some(Self {
            solid: SolidRect {
                left,
                top,
                right,
                bottom,
            },
            closure_x: right.checked_add(8).ok_or(BAD)?,
            closed: false,
        }))
    }
}

impl RoomRun {
    pub(super) fn advance_temple_behind_gate(&mut self) {
        let Some(gate) = &mut self.temple_behind_gate else {
            return;
        };
        let Some(x) = self
            .actor
            .horizontal
            .position()
            .checked_sub(self.bounds.left)
        else {
            return;
        };
        if !gate.closed && x > gate.closure_x {
            gate.closed = true;
            self.collision.temple_passage_solids[RETURN_GATE_SLOT] = Some(gate.solid);
        }
    }
}

/// Ceiling switches with persistent or room-local gates.
pub(super) struct CeilingPassages {
    pairs: Vec<TemplePassage>,
    first_slot: usize,
}

impl CeilingPassages {
    pub(super) fn load(room: &Node<'_>, name: &str) -> Result<Option<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid Temple ceiling switch or gate");
        // Room-local switches never enter the inherited four-bit ledger.
        let local = matches!(name, "lvl_c-01b" | "lvl_c-08b");
        let (expected, first_slot) = match name {
            "lvl_c-01b" | "lvl_c-08b" => (1, 4),
            "lvl_a-05" => (2, 0),
            "lvl_b-11" => (1, 2),
            "lvl_b-13" => (1, 3),
            _ => return Ok(None),
        };
        let entities = room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|group| &group.children);
        let switches: Vec<_> = entities
            .clone()
            .filter(|entity| entity.name == "dashSwitchV")
            .collect();
        if switches.is_empty() {
            return Ok(None);
        }
        let gates: Vec<_> = entities
            .filter(|entity| {
                entity.name == "templeGate"
                    && entity.attributes.iter().any(|(key, value)| {
                        *key == "type"
                            && matches!(value, Value::Text(value) if value == "NearestSwitch")
                    })
            })
            .collect();
        let flag = |node: &Node<'_>, name| {
            node.attributes
                .iter()
                .any(|(key, value)| *key == name && *value == Value::Bool(true))
        };
        if switches.len() != expected
            || gates.len() != expected
            || switches
                .iter()
                .any(|switch| !flag(switch, "ceiling") || flag(switch, "persistent") == local)
            || name == "lvl_c-08b"
                && !switches[0]
                    .attributes
                    .contains(&("persistent", Value::Bool(false)))
            || name == "lvl_c-01b"
                && (!matches!(
                    (
                        coord(switches[0], "id"),
                        coord(switches[0], "x"),
                        coord(switches[0], "y")
                    ),
                    (Some(58), Some(112), Some(16))
                ) || !matches!(
                    (
                        coord(gates[0], "id"),
                        coord(gates[0], "x"),
                        coord(gates[0], "y"),
                        coord(gates[0], "height")
                    ),
                    (Some(47), Some(208), Some(32), Some(40))
                ))
        {
            return Err(BAD);
        }
        let rect = |node, width, height| {
            let left = coord(node, "x").ok_or(BAD)?;
            let top = coord(node, "y").ok_or(BAD)?;
            Ok(SolidRect {
                left,
                top,
                right: left.checked_add(width).ok_or(BAD)?,
                bottom: top.checked_add(height).ok_or(BAD)?,
            })
        };
        let gate_rect = |node| {
            rect(
                node,
                8,
                coord(node, "height")
                    .filter(|h| (1..=256).contains(h))
                    .ok_or(BAD)?,
            )
        };
        let gate_rects = gates
            .into_iter()
            .map(gate_rect)
            .collect::<Result<Vec<_>, _>>()?;
        let mut switch_rects = switches
            .into_iter()
            .map(|switch| rect(switch, 16, 8))
            .collect::<Result<Vec<_>, _>>()?;
        switch_rects.sort_by_key(|switch| (switch.left, switch.top));
        let mut used = [false; 2];
        let mut pairs = Vec::with_capacity(expected);
        for switch in switch_rects {
            let distance = |gate: SolidRect| {
                let x = i128::from(switch.left) - i128::from(gate.left);
                let y = i128::from(switch.top) - i128::from(gate.top);
                x * x + y * y
            };
            let index = if let [a, b] = gate_rects.as_slice() {
                let (a, b) = (distance(*a), distance(*b));
                (a != b).then_some(usize::from(b < a)).ok_or(BAD)?
            } else {
                0
            };
            if std::mem::replace(&mut used[index], true) {
                return Err(BAD);
            }
            pairs.push(TemplePassage {
                switch,
                gate: gate_rects[index],
                opened_after: None,
            });
        }
        Ok(Some(Self { pairs, first_slot }))
    }

    fn refresh(&self, slots: &mut [Option<SolidRect>; 4]) {
        // The one-pair c-08b room also owns a separate return gate in slot 2.
        for (pair, slots) in self.pairs.iter().zip(slots.chunks_exact_mut(2)) {
            slots.copy_from_slice(&pair.solids());
        }
    }

    pub(super) fn solids(&self) -> [Option<SolidRect>; 4] {
        let mut solids = [None; 4];
        self.refresh(&mut solids);
        solids
    }
}

impl RoomRun {
    // The local switch slides out of this diagonal dash. Subsequent
    // foreground contact preserves x flight but stops the upward component.
    pub(super) fn c01b_switch_dash(
        &mut self,
        actor: &mut NormalLocomotion,
        dash: &OrdinaryDash,
        phase: &mut DashTick,
    ) -> Option<bool> {
        if self.name != "lvl_c-01b"
            || dash.resolved_aim() != [-std::f32::consts::FRAC_1_SQRT_2; 2]
            || !matches!(*phase, DashTick::Contact { vertical: true, .. })
        {
            return Some(false);
        }
        let Some(gates) = &mut self.temple_ceiling else {
            return Some(false);
        };
        let pair = gates.pairs.first_mut()?;
        let x = actor.horizontal.position().checked_sub(self.bounds.left)?;
        let y = actor
            .vertical
            .axis
            .position()
            .checked_sub(self.bounds.top)?;
        let top = y.checked_sub(11)?;
        let overlap = i64::from(x) + 4 > i64::from(pair.switch.left)
            && i64::from(x) - 4 < i64::from(pair.switch.right);
        if pair.opened_after.is_none()
            && dash.has_remaining_ticks()
            && top == pair.switch.bottom
            && overlap
            && matches!(
                *phase,
                DashTick::Contact {
                    horizontal: false,
                    ..
                }
            )
        {
            pair.opened_after = Some(OPEN_TICKS);
            gates.refresh(&mut self.collision.temple_passage_solids);
            let x = x.checked_sub(1)?;
            let y = y.checked_sub(1)?;
            if self.collision.blocks_standing(CollisionProbe::Up, x, y) {
                return Some(false);
            }
            actor.horizontal = PixelAxis::from_snapshot(
                x.checked_add(self.bounds.left)?,
                actor.horizontal.remainder(),
            )?;
            actor.vertical.axis = PixelAxis::new(y.checked_add(self.bounds.top)?);
            actor.vertical.speed = dash.resolved_aim()[1] * 240.0;
            *phase = DashTick::Burst;
            Some(false)
        } else {
            Some(
                pair.opened_after.is_some_and(|ticks| ticks > 0)
                    && top == pair.switch.top
                    && i64::from(x) + 4 >= i64::from(pair.switch.left)
                    && i64::from(x) - 4 < i64::from(pair.switch.right)
                    && self
                        .collision
                        .tile_blocks_posture(x, y.checked_sub(1)?, false),
            )
        }
    }

    pub(super) fn press_temple_ceiling_switch(&mut self, actor: NormalLocomotion, crouched: bool) {
        let Some(gates) = &mut self.temple_ceiling else {
            return;
        };
        let x = i64::from(actor.horizontal.position()) - i64::from(self.bounds.left);
        let top = i64::from(actor.vertical.axis.position())
            - i64::from(self.bounds.top)
            - if crouched { 6 } else { 11 };
        // The local c-01b diagonal has its own slide-through contact above.
        if self.name == "lvl_c-01b" {
            return;
        }
        for (index, pair) in gates.pairs.iter_mut().enumerate() {
            if pair.opened_after.is_none()
                && top == i64::from(pair.switch.bottom)
                && x + 4 > i64::from(pair.switch.left)
                && x - 4 < i64::from(pair.switch.right)
            {
                pair.opened_after = Some(OPEN_TICKS);
                if let Some(bit) = self
                    .temple_ceiling_pressed
                    .get_mut(gates.first_slot + index)
                {
                    *bit = true;
                }
            }
        }
        gates.refresh(&mut self.collision.temple_passage_solids);
    }
}

impl RoomRun {
    pub(super) fn c10_direct_update_eligible(&self) -> bool {
        self.temple_c10_gate.is_some()
            && matches!(self.recovery, super::Recovery::Active)
            && self.up_handoff.is_none()
            && self.down_handoff.is_none()
            && self.horizontal_handoff.is_none()
            && !self
                .ordinary_dash
                .is_some_and(super::DashControl::freezes_world_next)
            && !self.red_booster_freezing()
    }

    pub(super) fn advance_c10_gate_after_motion(&mut self, row: &RoomTick, eligible: bool) {
        if !eligible || row.left_bounds || row.side_exit.is_some() {
            return;
        }
        let Some(gate) = &mut self.temple_c10_gate else {
            return;
        };
        let feet = (!self.grip.crouched).then(|| {
            [
                i64::from(self.actor.horizontal.position()) - i64::from(self.bounds.left),
                i64::from(self.actor.vertical.axis.position()) - i64::from(self.bounds.top),
            ]
        });
        gate.step(feet, REFERENCE_DT);
        self.collision.temple_passage_solids[0] = gate.solid();
    }
}

pub(super) use c10::TempleC10Gate;

mod c10 {
    //! Room-visit owner for the central Mirror Temple touch-switch gate.

    use crate::{
        map::{Node, Value},
        room_collision::{coord, SolidRect},
    };

    const RADIUS: i64 = 15;
    const READY_SECONDS: f32 = 0.5;
    const OPEN_SECONDS: f32 = 0.2;

    #[derive(Clone, Copy)]
    enum GatePhase {
        Collecting(u8),
        PendingStart,
        Waiting(f32),
        Opening(f32),
        Open,
    }

    pub(crate) struct TempleC10Gate {
        closed: SolidRect,
        switches: Option<[[i32; 2]; 2]>,
        phase: GatePhase,
    }

    impl TempleC10Gate {
        pub(crate) fn load(room: &Node<'_>, width: i32, height: i32) -> Option<Self> {
            let entities = room
                .children
                .iter()
                .filter(|n| n.name == "entities")
                .flat_map(|g| &g.children);
            let mut gates = entities.clone().filter(|n| {
                n.name == "templeGate"
                    && n.attributes.iter().any(|(key, value)| {
                        *key == "type"
                            && matches!(value, Value::Text(kind) if kind == "TouchSwitches")
                    })
            });
            let gate = gates.next()?;
            if gates.next().is_some()
                || gate.attributes.iter().filter(|(k, _)| *k == "type").count() != 1
            {
                return None;
            }
            let number = |n: &Node<'_>, key: &str| {
                (n.attributes.iter().filter(|(k, _)| *k == key).count() == 1)
                    .then(|| coord(n, key))
                    .flatten()
            };
            let left = number(gate, "x")?;
            let top = number(gate, "y")?;
            let h = number(gate, "height")?;
            let right = left.checked_add(8)?;
            let bottom = top.checked_add(h)?;
            if left < 0 || top < 0 || h <= 0 || right > width || bottom > height {
                return None;
            }
            let mut switches = entities.filter(|n| n.name == "touchSwitch");
            let owner = |switch: &Node<'_>| {
                let id = number(switch, "id")?;
                let x = number(switch, "x")?;
                let y = number(switch, "y")?;
                (id >= 0 && (0..width).contains(&x) && (0..height).contains(&y))
                    .then_some((id, [x, y]))
            };
            let mut pair = || -> Option<[[i32; 2]; 2]> {
                let (a_id, a) = owner(switches.next()?)?;
                let (b_id, b) = owner(switches.next()?)?;
                (a_id != b_id && a != b && switches.next().is_none()).then_some([a, b])
            };
            Some(Self {
                closed: SolidRect {
                    left,
                    top,
                    right,
                    bottom,
                },
                switches: pair(),
                phase: GatePhase::Collecting(0),
            })
        }

        pub(crate) fn solid(&self) -> Option<SolidRect> {
            (!matches!(self.phase, GatePhase::Open)).then_some(self.closed)
        }

        pub(crate) fn step(&mut self, standing_feet: Option<[i64; 2]>, dt: f32) {
            self.phase = match self.phase {
                GatePhase::Collecting(mut seen) => {
                    if let (Some(switches), Some([x, y])) = (self.switches, standing_feet) {
                        for (i, [sx, sy]) in switches.into_iter().enumerate() {
                            let dx = (i64::from(sx) - x).abs().saturating_sub(4).max(0);
                            let dy = (y - 11 - i64::from(sy)).max(i64::from(sy) - (y - 2)).max(0);
                            if dx < RADIUS && dy < RADIUS {
                                seen |= 1 << i;
                            }
                        }
                    }
                    if seen == 0b11 {
                        GatePhase::PendingStart
                    } else {
                        GatePhase::Collecting(seen)
                    }
                }
                // The first wait starts on the next live update. After decrementing
                // either wait, resume its work only on a subsequent live update.
                GatePhase::PendingStart => GatePhase::Waiting(READY_SECONDS),
                GatePhase::Waiting(remaining) if remaining <= 0.0 => {
                    GatePhase::Opening(OPEN_SECONDS)
                }
                GatePhase::Waiting(remaining) => GatePhase::Waiting(remaining - dt),
                GatePhase::Opening(remaining) if remaining <= 0.0 => GatePhase::Open,
                GatePhase::Opening(remaining) => GatePhase::Opening(remaining - dt),
                GatePhase::Open => GatePhase::Open,
            };
        }
    }

    #[cfg(test)]
    mod tests {
        use crate::{
            locomotion::NormalLocomotion,
            map::{Map, Node, Value},
            movement::PixelAxis,
            room_run::{RoomInput, RoomRun},
            vertical::NormalVertical,
        };

        fn map() -> Map<'static> {
            Map {
                name: "test",
                root: Node {
                    name: "Map",
                    attributes: vec![],
                    children: vec![Node {
                        name: "levels",
                        attributes: vec![],
                        children: vec![Node {
                            name: "level",
                            attributes: vec![
                                ("name", Value::Text("lvl_test".into())),
                                ("x", Value::Short(-32)),
                                ("y", Value::Byte(8)),
                                ("width", Value::Byte(32)),
                                ("height", Value::Byte(32)),
                            ],
                            children: vec![Node {
                                name: "solids",
                                attributes: vec![(
                                    "innerText",
                                    Value::Text("0000\n0000\n1111".into()),
                                )],
                                children: vec![],
                            }],
                        }],
                    }],
                },
            }
        }

        fn checkpoint(x: i32, y: i32) -> NormalLocomotion {
            NormalLocomotion {
                horizontal: PixelAxis::new(x),
                horizontal_speed: 0.0,
                vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
            }
        }

        fn temple_c10_test_map(name: &'static str, pair: &[(i32, i32, i32)]) -> Map<'static> {
            let mut m = map();
            m.name = "5-MirrorTemple";
            let level = &mut m.root.children[0].children[0];
            level.attributes = vec![
                ("name", Value::Text(name.into())),
                ("x", Value::Int(-48)),
                ("y", Value::Int(-24)),
                ("width", Value::Int(160)),
                ("height", Value::Int(64)),
            ];
            level.children[0].attributes[0].1 = Value::Text(
                format!(
                    "{}{}",
                    "00000000000000000000\n".repeat(5),
                    "11111111111111111111"
                )
                .into(),
            );
            let mut entities = vec![Node {
                name: "templeGate",
                attributes: vec![
                    ("type", Value::Text("TouchSwitches".into())),
                    ("x", Value::Int(136)),
                    ("y", Value::Int(8)),
                    ("height", Value::Int(32)),
                ],
                children: vec![],
            }];
            entities.extend(pair.iter().map(|&(id, x, y)| Node {
                name: "touchSwitch",
                attributes: vec![
                    ("id", Value::Int(id)),
                    ("x", Value::Int(x)),
                    ("y", Value::Int(y)),
                ],
                children: vec![],
            }));
            level.children.push(Node {
                name: "entities",
                attributes: vec![],
                children: entities,
            });
            m
        }

        fn step_temple_c10(run: &mut RoomRun, m: &Map<'_>, input: u8) {
            run.step_with_lifecycle(m, RoomInput::from_code(input).unwrap(), Default::default())
                .unwrap();
        }

        #[test]
        fn temple_c10_two_ordinary_switches_open_after_both_waits_and_reload_is_closed() {
            // This second switch only just overlaps both hurtbox axes at entry.
            // The overlap is strict but outside a circular radius of 15.
            let m = temple_c10_test_map("lvl_c-10", &[(3, 32, 34), (9, 96, 52)]);
            let fresh = || RoomRun::load(&m, "lvl_c-10", checkpoint(-40, 16)).unwrap();
            let mut run = fresh();
            let closed = [88, -16, 96, 16];
            assert_eq!(run.temple_passage_markers().next(), Some(closed));
            for _ in 0..120 {
                step_temple_c10(&mut run, &m, b'2');
                if run.actor.horizontal.position() + 48 > 77 {
                    break;
                }
            }
            assert!(run.actor.horizontal.position() + 48 > 77);
            for _ in 0..44 {
                assert_eq!(run.temple_passage_markers().next(), Some(closed));
                step_temple_c10(&mut run, &m, b'0');
            }
            assert_eq!(run.temple_passage_markers().next(), Some(closed));
            step_temple_c10(&mut run, &m, b'0');
            assert_eq!(run.temple_passage_markers().next(), None);
            for _ in 0..120 {
                step_temple_c10(&mut run, &m, b'2');
                if run.actor.horizontal.position() > 96 {
                    break;
                }
            }
            assert!(run.actor.horizontal.position() > 96);
            assert_eq!(fresh().temple_passage_markers().next(), Some(closed));
        }

        #[test]
        fn temple_c10_direct_and_lifecycle_steps_share_one_gate_update() {
            for mode in 0..8 {
                for second_contact in [false, true] {
                    let y = if second_contact { 52 } else { 53 };
                    let m = temple_c10_test_map("lvl_c-10", &[(3, 32, 34), (9, 96, y)]);
                    let mut run = RoomRun::load(&m, "lvl_c-10", checkpoint(-40, 16)).unwrap();
                    if matches!(mode, 4 | 7) {
                        run.enable_ordinary_dash();
                    }
                    let step = |run: &mut RoomRun, code| {
                        let input = RoomInput::from_code(code).unwrap();
                        let grip = Default::default();
                        match mode {
                            0 => run.step(input).unwrap(),
                            1 => run.step_with_grip(input, grip).unwrap(),
                            2 => run.step_with_story(input, grip).unwrap(),
                            3 | 4 => run.step_with_dash(input, grip, false).unwrap(),
                            5 => run.step_playable_lifecycle(&m, input, grip).unwrap().0,
                            6 => {
                                run.step_with_dash_lifecycle(&m, input, grip, false)
                                    .unwrap()
                                    .0
                            }
                            7 => {
                                run.step_with_dash_buttons_lifecycle(
                                    &m,
                                    input,
                                    grip,
                                    Default::default(),
                                )
                                .unwrap()
                                .0
                            }
                            _ => unreachable!(),
                        }
                    };
                    for _ in 0..120 {
                        step(&mut run, b'2');
                        if run.actor.horizontal.position() + 48 > 77 {
                            break;
                        }
                    }
                    assert!(run.actor.horizontal.position() + 48 > 77);
                    for age in 1..=60 {
                        step(&mut run, b'0');
                        let closed = !second_contact || age < 45;
                        assert_eq!(
                            run.temple_passage_markers().next().is_some(),
                            closed,
                            "mode {mode}, age {age}, admitted {second_contact}"
                        );
                    }
                }
            }
        }

        #[test]
        fn temple_c10_tangent_omitted_malformed_and_foreign_bindings_do_not_open() {
            type Case = (&'static str, &'static [(i32, i32, i32)], bool);
            let cases: &[Case] = &[
                ("lvl_c-10", &[(3, 32, 34), (9, 96, 53)], true),
                ("lvl_c-10", &[(3, 32, 34)], true),
                ("lvl_c-10", &[(3, 32, 34), (3, 96, 34)], true),
                ("lvl_c-10", &[(3, 32, 34), (9, 160, 34)], true),
                ("lvl_c-10", &[(3, 32, 34), (9, 32, 34)], true),
                ("lvl_c-10", &[(3, 32, 34), (9, 96, 34), (10, 118, 34)], true),
                ("lvl_c-11", &[(3, 32, 34), (9, 96, 34)], false),
            ];
            for &(name, pair, expected_solid) in cases {
                let m = temple_c10_test_map(name, pair);
                let mut run = RoomRun::load(&m, name, checkpoint(-40, 16)).unwrap();
                for _ in 0..120 {
                    if run.actor.horizontal.position() + 48 > 99 {
                        break;
                    }
                    step_temple_c10(&mut run, &m, b'2');
                }
                assert!(run.actor.horizontal.position() + 48 > 99);
                for _ in 0..60 {
                    step_temple_c10(&mut run, &m, b'0');
                }
                assert_eq!(
                    run.temple_passage_markers().next().is_some(),
                    expected_solid,
                    "{name} {pair:?}"
                );
                if expected_solid {
                    for _ in 0..100 {
                        step_temple_c10(&mut run, &m, b'2');
                    }
                    assert_eq!(run.actor.horizontal.position(), 84, "{name} {pair:?}");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{map::Map, movement::PixelAxis, vertical::NormalVertical};

    #[test]
    fn lower_temple_seam_keeps_source_pose_then_locks_destination() {
        let room = |name, x| Node {
            name: "level",
            attributes: vec![
                ("name", Value::Text(name)),
                ("x", Value::Byte(x)),
                ("y", Value::Byte(0)),
                ("width", Value::Byte(96)),
                ("height", Value::Byte(32)),
            ],
            children: vec![Node {
                name: "solids",
                attributes: vec![(
                    "innerText",
                    Value::Text("000000000000\n000000000000\n000000000000\n111111111111".into()),
                )],
                children: vec![],
            }],
        };
        let mut map = Map {
            name: "5-MirrorTemple",
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: vec![room("lvl_c-00".into(), 0), room("lvl_c-01".into(), 96)],
                }],
            },
        };
        let actor = NormalLocomotion {
            horizontal: PixelAxis::new(91),
            horizontal_speed: 90.0,
            vertical: NormalVertical::new(PixelAxis::new(24), 0.0),
        };
        let step = |run: &mut RoomRun, name: &Map<'_>, direction| {
            run.step_with_dash_buttons_lifecycle(
                name,
                RoomInput {
                    direction,
                    jump_held: false,
                },
                GripInput::default(),
                Default::default(),
            )
            .unwrap()
            .0
        };
        let mut from = RoomRun::load(&map, "lvl_c-00", actor).unwrap();
        from.enable_ordinary_dash();
        assert_eq!(step(&mut from, &map, Direction::Right).side_exit, None);
        let edge = from.actor;
        assert!(from.temple_c01_departure && !from.ended);
        assert!(from
            .enter_side_room(&map, super::super::SideExit::Right)
            .is_err());
        let release = step(&mut from, &map, Direction::Left);
        assert_eq!(release.side_exit, Some(super::super::SideExit::Right));
        assert_eq!(from.actor, edge);
        let mut to = from
            .enter_side_room(&map, super::super::SideExit::Right)
            .unwrap();
        assert_eq!(to.horizontal_handoff.unwrap().remaining, 39);
        assert_eq!(
            to.actor.horizontal.position(),
            edge.horizontal.position() + 1
        );
        for remaining in (0..39).rev() {
            step(&mut to, &map, Direction::Left);
            assert_eq!(to.horizontal_handoff.map_or(0, |h| h.remaining), remaining);
            assert_eq!(to.actor.horizontal_speed, 90.0);
        }
        assert_eq!(to.actor.horizontal.position(), 100);
        step(&mut to, &map, Direction::Left);
        assert!(to.actor.horizontal_speed < 90.0);
        map.name = "unrelated";
        let mut ordinary = RoomRun::load(&map, "lvl_c-00", actor).unwrap();
        ordinary.enable_ordinary_dash();
        assert_eq!(
            step(&mut ordinary, &map, Direction::Right).side_exit,
            Some(super::super::SideExit::Right)
        );
        assert!(ordinary
            .enter_side_room(&map, super::super::SideExit::Right)
            .unwrap()
            .horizontal_handoff
            .is_none());
    }

    #[test]
    fn temple_descent_uses_local_airborne_boundary_and_one_landing_release() {
        let map = Map {
            name: "synthetic",
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: vec![Node {
                        name: "level",
                        attributes: vec![
                            ("name", Value::Text("lvl_c-00".into())),
                            ("x", Value::Short(-992)),
                            ("y", Value::Short(1584)),
                            ("width", Value::Short(320)),
                            ("height", Value::Short(256)),
                        ],
                        children: vec![Node {
                            name: "solids",
                            attributes: vec![(
                                "innerText",
                                Value::Text(
                                    ("0000000000000000000000000000000000000000\n".repeat(31)
                                        + "1111111111111111111111111111111111111111")
                                        .into(),
                                ),
                            )],
                            children: vec![],
                        }],
                    }],
                }],
            },
        };
        let actor = NormalLocomotion {
            horizontal: PixelAxis::new(-752),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(1764), 160.0),
        };
        let mut room = RoomRun::load(&map, "lvl_c-00", actor).unwrap();
        let held = RoomInput {
            direction: Direction::Right,
            jump_held: true,
        };
        assert!(room.advance_temple_descent(held).unwrap().is_none());
        room.temple_descent = Some(TempleDescent::Watching);
        assert!(room.advance_temple_descent(held).unwrap().is_none());

        // Standing deeper in the shaft does not seize ordinary control.
        room.actor.vertical.axis = PixelAxis::new(1832);
        assert!(room.advance_temple_descent(held).unwrap().is_none());
        room.actor.vertical.axis = PixelAxis::new(1765);
        let (first, active) = room.advance_temple_descent(held).unwrap().unwrap();
        assert_eq!(active, LifecycleEvent::Active);
        assert!(!first.motion.jumped && !first.motion.before_move_grounded);
        assert!(room.actor.horizontal_speed < 0.0);
        assert_eq!(room.actor.vertical.speed, 163.75);
        for _ in 0..100 {
            if room.temple_descent == Some(TempleDescent::Landed(0)) {
                break;
            }
            room.advance_temple_descent(held).unwrap().unwrap();
        }
        assert!(room.temple_descent == Some(TempleDescent::Landed(0)));
        assert_eq!(room.actor.vertical.axis, PixelAxis::new(1832));
        let landed = room.actor;
        for i in 1..=DESCENT_RECOVERY_UPDATES {
            let (row, event) = room.advance_temple_descent(held).unwrap().unwrap();
            assert_eq!(room.actor, landed);
            assert!(!row.motion.jumped);
            assert_eq!(
                event,
                if i == DESCENT_RECOVERY_UPDATES {
                    LifecycleEvent::ControlsReady
                } else {
                    LifecycleEvent::Active
                }
            );
        }
        assert!(room.advance_temple_descent(held).unwrap().is_none());
        assert!(room.advance_temple_descent(held).unwrap().is_none());
    }

    #[test]
    fn void_return_uses_authored_wake_spawn_only_after_the_contact_delay() {
        let level = |name: &'static str, left, top, spawns: &[u8]| {
            let y = if name == "lvl_c-00" { 56 } else { 50 };
            let mut room = Node {
                name: "level",
                attributes: vec![
                    ("name", Value::Text(name.into())),
                    ("x", Value::Short(left)),
                    ("y", Value::Short(top)),
                    ("width", Value::Byte(160)),
                    ("height", Value::Byte(96)),
                ],
                children: vec![Node {
                    name: "entities",
                    attributes: vec![],
                    children: spawns
                        .iter()
                        .map(|&x| Node {
                            name: "player",
                            attributes: vec![("x", Value::Byte(x)), ("y", Value::Byte(y))],
                            children: vec![],
                        })
                        .collect(),
                }],
            };
            if name == "lvl_c-00" {
                let floor = "00000000000000000000\n".repeat(7) + "11111111111111111111";
                room.children.push(Node {
                    name: "solids",
                    attributes: vec![("innerText", Value::Text(floor.into()))],
                    children: vec![],
                });
            }
            room
        };
        let map = Map {
            name: "synthetic",
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: vec![
                        level("lvl_void", 0, 0, &[60]),
                        level("lvl_c-00", -1100, 1700, &[37, 44]),
                    ],
                }],
            },
        };
        let actor = NormalLocomotion {
            horizontal: PixelAxis::new(60),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(50), 0.0),
        };
        let mut room = RoomRun::load(&map, "lvl_void", actor).unwrap();
        room.enable_ordinary_dash();
        room.temple_void = Some(TempleVoid {
            age: VOID_STEERING_TICK,
            x: PixelAxis::new(125),
            y: PixelAxis::new(60),
            speed: [0.0; 2],
            dash: SeekerDash::Unused,
            cracks: vec![],
            rebound: None,
            handoff: SeekerHandoff::Steering,
        });
        let neutral = RoomInput {
            direction: Direction::Neutral,
            jump_held: false,
        };
        let left_jump = RoomInput {
            direction: Direction::Left,
            jump_held: true,
        };
        for _ in 0..200 {
            room.step_with_dash_lifecycle(&map, neutral, GripInput::default(), false)
                .unwrap();
            assert!(room.mirror_void_return_room(&map).unwrap().is_none());
        }
        room.temple_void.as_mut().unwrap().handoff = SeekerHandoff::Contact;
        for _ in 0..150 {
            room.step_with_dash_lifecycle(&map, left_jump, GripInput::default(), true)
                .unwrap();
            assert!(room.mirror_void_return_room(&map).unwrap().is_none());
        }
        assert_eq!(room.actor, actor);
        room.step_with_dash_lifecycle(&map, left_jump, GripInput::default(), true)
            .unwrap();
        let mut wake = room.mirror_void_return_room(&map).unwrap().unwrap();
        assert_eq!(wake.name, "lvl_c-00");
        assert_eq!(wake.actor.horizontal.position(), -1063);
        assert_eq!(wake.actor.vertical.axis.position(), 1756);
        assert!(wake.has_ordinary_dash());
        let parked = wake.actor;
        let held_right = RoomInput {
            direction: Direction::Right,
            jump_held: false,
        };
        use crate::room_run::LifecycleEvent;
        for age in 1..=190 {
            let input = if (10..=29).contains(&age) || age >= 184 {
                held_right
            } else {
                neutral
            };
            let (tick, event) = wake
                .step_with_dash_lifecycle(&map, input, GripInput::default(), false)
                .unwrap();
            assert_eq!(wake.temple_void_wake_age, Some(age));
            if age == 190 {
                assert!(matches!(event, LifecycleEvent::ControlsReady));
            } else {
                assert!(matches!(event, LifecycleEvent::Active));
            }
            assert!(!tick.motion.jumped && !tick.left_bounds && tick.side_exit.is_none());
            assert_eq!(wake.actor, parked);
            assert!(wake.mirror_void_return_room(&map).unwrap().is_none());
        }
        let (_, event) = wake
            .step_with_dash_lifecycle(&map, held_right, GripInput::default(), false)
            .unwrap();
        assert!(matches!(event, LifecycleEvent::Active));
        assert_eq!(wake.temple_void_wake_age, None);
        assert_eq!(
            wake.actor.horizontal.position(),
            parked.horizontal.position()
        );
        assert_eq!(wake.actor.vertical.axis, parked.vertical.axis);
        assert_eq!(wake.actor.horizontal.remainder(), 0.277_778_86);
        assert_eq!(wake.actor.horizontal_speed, 16.666_698);
    }

    #[test]
    fn seeker_homing_ignores_steering_until_strict_contact() {
        let parked = [60, 60];
        assert!(!seeker_overlaps_parked([69, 57], parked));
        assert!(seeker_overlaps_parked([68, 57], parked));
        assert!(!seeker_overlaps_parked([60, 44], parked));
        assert!(seeker_overlaps_parked([60, 45], parked));
        assert!(!seeker_overlaps_parked([60, 65], parked));

        let room = Node {
            name: "level",
            attributes: vec![("width", Value::Int(160)), ("height", Value::Int(96))],
            children: vec![],
        };
        let bounds = Bounds {
            left: 0,
            top: 0,
            right: 160,
            bottom: 96,
        };
        let collision = RoomCollision::from_room(&room).unwrap();
        let create = || TempleVoid {
            age: VOID_STEERING_TICK,
            x: PixelAxis::from_snapshot(109, 0.4).unwrap(),
            y: PixelAxis::from_snapshot(68, 0.08).unwrap(),
            speed: [-95.0, 0.0],
            dash: SeekerDash::Free,
            cracks: vec![],
            rebound: None,
            handoff: SeekerHandoff::Steering,
        };
        let mut walk = create();
        let mut contrary = create();
        let step = |v: &mut TempleVoid, direction, motion, dash| {
            v.advance(
                RoomInput {
                    direction,
                    jump_held: false,
                },
                GripInput {
                    held: false,
                    motion,
                },
                dash,
                parked,
                bounds,
                &collision,
            )
            .unwrap()
        };
        for time in 0..15 {
            assert_eq!(
                step(&mut walk, Direction::Left, ClimbMotion::Hold, false),
                [false; 2]
            );
            assert_eq!(
                step(&mut contrary, Direction::Right, ClimbMotion::Down, true),
                [false; 2]
            );
            assert_eq!([walk.x, walk.y], [contrary.x, contrary.y]);
            assert_eq!(walk.speed, contrary.speed);
            if time < 14 {
                assert!(matches!(walk.handoff, SeekerHandoff::Homing { .. }));
                assert!(!seeker_overlaps_parked(
                    [walk.x.position(), walk.y.position()],
                    parked
                ));
            }
        }
        assert!(matches!(walk.handoff, SeekerHandoff::Contact));
        assert!(matches!(contrary.handoff, SeekerHandoff::Contact));
        let at_contact = [walk.x, walk.y];
        step(&mut walk, Direction::Right, ClimbMotion::Hold, true);
        assert!(matches!(walk.handoff, SeekerHandoff::AwaitingTransition(1)));
        assert_eq!([walk.x, walk.y], at_contact);
        assert_eq!(walk.speed, [0.0; 2]);

        let mut outside = create();
        outside.x = PixelAxis::new(110);
        outside.speed = [0.0; 2];
        step(&mut outside, Direction::Neutral, ClimbMotion::Hold, false);
        assert!(matches!(outside.handoff, SeekerHandoff::Steering));
    }

    #[test]
    fn c01b_ceiling_is_a_nonpersistent_local_pair() {
        let entity = |name, attributes| Node {
            name,
            attributes,
            children: vec![],
        };
        let room = |persistent| Node {
            name: "level",
            attributes: vec![
                ("name", Value::Text("lvl_c-01b".into())),
                ("x", Value::Int(-128)),
                ("y", Value::Int(2432)),
                ("width", Value::Int(320)),
                ("height", Value::Int(184)),
            ],
            children: vec![Node {
                name: "entities",
                attributes: vec![],
                children: vec![
                    entity(
                        "dashSwitchV",
                        vec![
                            ("id", Value::Int(58)),
                            ("x", Value::Int(112)),
                            ("y", Value::Int(16)),
                            ("ceiling", Value::Bool(true)),
                            ("persistent", Value::Bool(persistent)),
                        ],
                    ),
                    entity(
                        "templeGate",
                        vec![
                            ("id", Value::Int(47)),
                            ("x", Value::Int(208)),
                            ("y", Value::Int(32)),
                            ("height", Value::Int(40)),
                            ("type", Value::Text("NearestSwitch".into())),
                        ],
                    ),
                    entity(
                        "templeGate",
                        vec![
                            ("id", Value::Int(32)),
                            ("x", Value::Int(8)),
                            ("y", Value::Int(16)),
                            ("height", Value::Int(32)),
                            ("type", Value::Text("CloseBehindPlayer".into())),
                        ],
                    ),
                ],
            }],
        };
        let valid = room(false);
        let group = &valid.children[0].children;
        assert_eq!(group.len(), 3);
        let mut gates = CeilingPassages::load(&valid, "lvl_c-01b").unwrap().unwrap();
        assert_eq!(gates.first_slot, 4);
        assert_eq!(gates.pairs.len(), 1);
        assert_eq!(gates.solids()[0].unwrap().left, 112);
        assert_eq!(gates.solids()[1].unwrap().left, 208);
        gates.pairs[0].opened_after = Some(OPEN_TICKS);
        assert!(gates.solids()[0].is_none());
        assert!(gates.solids()[1].is_some());
        gates.pairs[0].opened_after = Some(0);
        assert!(gates.solids().iter().all(Option::is_none));
        assert!(CeilingPassages::load(&room(true), "lvl_c-01b").is_err());

        let map = Map {
            name: "5-MirrorTemple",
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: vec![valid],
                }],
            },
        };
        let actor = NormalLocomotion {
            horizontal: PixelAxis::new(-20),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(2496), 0.0),
        };
        let mut previous = RoomRun::load(&map, "lvl_c-01b", actor).unwrap();
        previous.temple_ceiling_pressed = [true, true, true, true];
        previous.temple_switch_pressed = true;
        previous.temple_ceiling = Some(gates);
        previous.advance_temple_gate();
        assert_eq!(previous.temple_passage_markers().count(), 0);

        let mut reentered = RoomRun::load(&map, "lvl_c-01b", actor).unwrap();
        reentered.inherit_temple_gate(&previous);
        assert!(reentered.temple_switch_pressed);
        assert_eq!(reentered.temple_ceiling_pressed, [true; 4]);
        assert!(reentered
            .temple_passage_markers()
            .eq([[-16, 2448, 0, 2456], [80, 2464, 88, 2504]]));
    }

    #[test]
    fn c08b_local_ceiling_opens_independently_of_the_closed_entrance() {
        let entity = |name, attributes| Node {
            name,
            attributes,
            children: vec![],
        };
        let room = |persistent| Node {
            name: "level",
            attributes: vec![
                ("name", Value::Text("lvl_c-08b".into())),
                ("x", Value::Int(100)),
                ("y", Value::Int(200)),
                ("width", Value::Int(160)),
                ("height", Value::Int(96)),
            ],
            children: vec![Node {
                name: "entities",
                attributes: vec![],
                children: vec![
                    entity(
                        "templeGate",
                        vec![
                            ("x", Value::Int(8)),
                            ("y", Value::Int(24)),
                            ("height", Value::Int(40)),
                            ("type", Value::Text("CloseBehindPlayer".into())),
                        ],
                    ),
                    entity(
                        "dashSwitchV",
                        vec![
                            ("x", Value::Int(64)),
                            ("y", Value::Int(16)),
                            ("ceiling", Value::Bool(true)),
                            ("persistent", Value::Bool(persistent)),
                        ],
                    ),
                    entity(
                        "templeGate",
                        vec![
                            ("x", Value::Int(120)),
                            ("y", Value::Int(16)),
                            ("height", Value::Int(40)),
                            ("type", Value::Text("NearestSwitch".into())),
                        ],
                    ),
                ],
            }],
        };
        assert!(CeilingPassages::load(&room(true), "lvl_c-08b").is_err());
        let map = Map {
            name: "5-MirrorTemple",
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: vec![room(false)],
                }],
            },
        };
        let actor = |x, y| NormalLocomotion {
            horizontal: PixelAxis::new(x),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
        };
        let mut run = RoomRun::load(&map, "lvl_c-08b", actor(172, 264)).unwrap();
        let switch = [164, 216, 180, 224];
        let front = [220, 216, 228, 256];
        let back = [108, 224, 116, 264];
        assert!(run.temple_passage_markers().eq([switch, front]));
        run.advance_temple_behind_gate();
        run.advance_temple_gate();
        run.press_temple_ceiling_switch(actor(160, 235), false);
        assert!(run.temple_passage_markers().eq([switch, front, back]));

        run.enable_ordinary_dash();
        let input = RoomInput {
            direction: Direction::Neutral,
            jump_held: false,
        };
        let grip = GripInput {
            held: false,
            motion: ClimbMotion::Up,
        };
        for tick in 0..14 {
            run.step_with_dash_lifecycle(&map, input, grip, tick == 0)
                .unwrap();
            if run.temple_passage_markers().count() == 2 {
                break;
            }
        }
        assert!(run.temple_passage_markers().eq([front, back]));
        for _ in 1..OPEN_TICKS {
            run.advance_temple_gate();
            assert!(run.temple_passage_markers().eq([front, back]));
        }
        run.advance_temple_gate();
        assert!(run.temple_passage_markers().eq([back]));
        assert_eq!(run.temple_ceiling_pressed, [false; 4]);
        let mut again = RoomRun::load(&map, "lvl_c-08b", actor(112, 264)).unwrap();
        again.inherit_temple_gate(&run);
        assert!(again.temple_passage_markers().eq([switch, front]));
    }

    #[test]
    fn depths_ceiling_switches_keep_four_independent_persistent_bits() {
        let room = |name: &'static str, left, switch_columns: &[i32]| Node {
            name: "level",
            attributes: vec![
                ("name", Value::Text(name.into())),
                ("x", Value::Int(left)),
                ("y", Value::Int(0)),
                ("width", Value::Int(160)),
                ("height", Value::Int(96)),
            ],
            children: vec![Node {
                name: "entities",
                attributes: vec![],
                children: switch_columns
                    .iter()
                    .flat_map(|&x| {
                        [
                            Node {
                                name: "dashSwitchV",
                                attributes: vec![
                                    ("x", Value::Int(x)),
                                    ("y", Value::Int(24)),
                                    ("ceiling", Value::Bool(true)),
                                    ("persistent", Value::Bool(true)),
                                ],
                                children: vec![],
                            },
                            Node {
                                name: "templeGate",
                                attributes: vec![
                                    ("x", Value::Int(x + 24)),
                                    ("y", Value::Int(32)),
                                    ("height", Value::Int(32)),
                                    ("type", Value::Text("NearestSwitch".into())),
                                ],
                                children: vec![],
                            },
                        ]
                    })
                    .collect(),
            }],
        };
        let m = Map {
            name: "5-MirrorTemple",
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: vec![
                        room("lvl_a-05", 0, &[24, 104]),
                        room("lvl_b-11", 160, &[24]),
                        room("lvl_b-13", 320, &[24]),
                    ],
                }],
            },
        };
        let actor = |x| NormalLocomotion {
            horizontal: PixelAxis::new(x),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(43), 0.0),
        };
        let mut a = RoomRun::load(&m, "lvl_a-05", actor(32)).unwrap();
        let mut b11 = RoomRun::load(&m, "lvl_b-11", actor(192)).unwrap();
        let mut b13 = RoomRun::load(&m, "lvl_b-13", actor(352)).unwrap();
        assert_eq!(a.temple_passage_markers().count(), 4);
        assert_eq!(b11.temple_passage_markers().count(), 2);
        assert_eq!(b13.temple_passage_markers().count(), 2);

        b13.press_temple_ceiling_switch(actor(352), false);
        a.inherit_temple_gate(&b13);
        b11.inherit_temple_gate(&a);
        assert_eq!(b11.temple_ceiling_pressed, [false, false, false, true]);
        assert_eq!(a.temple_passage_markers().count(), 4);
        assert_eq!(b11.temple_passage_markers().count(), 2);

        b11.press_temple_ceiling_switch(actor(192), false);
        a.inherit_temple_gate(&b11);
        assert_eq!(a.temple_ceiling_pressed, [false, false, true, true]);
        assert_eq!(a.temple_passage_markers().count(), 4);
        let mut b13_return = RoomRun::load(&m, "lvl_b-13", actor(352)).unwrap();
        b13_return.inherit_temple_gate(&a);
        assert_eq!(b13_return.temple_passage_markers().count(), 0);

        a.press_temple_ceiling_switch(actor(112), false);
        b11.inherit_temple_gate(&a);
        a.inherit_temple_gate(&b11);
        assert_eq!(a.temple_ceiling_pressed, [false, true, true, true]);
        assert!(a
            .temple_passage_markers()
            .eq([[24, 24, 40, 32], [48, 32, 56, 64]]));
        assert_eq!(b11.temple_passage_markers().count(), 0);
        a.press_temple_ceiling_switch(actor(32), false);
        b13_return.inherit_temple_gate(&a);
        assert_eq!(b13_return.temple_ceiling_pressed, [true; 4]);
        assert_eq!(b13_return.temple_passage_markers().count(), 0);
    }

    #[test]
    fn b16_floor_buttons_need_independent_downward_contact_and_reset_on_reload() {
        use crate::{
            climb::ClimbMotion,
            movement::Direction,
            room_run::{DashButtons, DashInput, GripInput, RoomInput},
        };
        let entities = || Node {
            name: "entities",
            attributes: vec![],
            children: [32, 272]
                .into_iter()
                .map(|switch_x| Node {
                    name: "dashSwitchV",
                    attributes: vec![
                        ("x", Value::Int(switch_x)),
                        ("y", Value::Int(128)),
                        ("ceiling", Value::Bool(false)),
                        ("persistent", Value::Bool(false)),
                    ],
                    children: vec![],
                })
                .collect(),
        };
        let room = |name: &'static str| Node {
            name: "level",
            attributes: vec![
                ("name", Value::Text(name.into())),
                ("x", Value::Int(0)),
                ("y", Value::Int(0)),
                ("width", Value::Int(320)),
                (
                    "height",
                    Value::Int(if name == "lvl_void" { 384 } else { 160 }),
                ),
            ],
            children: vec![
                Node {
                    name: "solids",
                    attributes: vec![(
                        "innerText",
                        Value::Text((("0".repeat(40) + "\n").repeat(17) + &"1".repeat(40)).into()),
                    )],
                    children: vec![],
                },
                {
                    let mut group = entities();
                    group.children.push(Node {
                        name: "player",
                        // Keep the seeker movement regression outside the
                        // proximity radius in this synthetic void.
                        attributes: vec![
                            ("x", Value::Int(20)),
                            ("y", Value::Int(if name == "lvl_void" { 376 } else { 136 })),
                        ],
                        children: vec![],
                    });
                    group.children.push(Node {
                        name: "playerSeeker",
                        attributes: vec![("x", Value::Int(100)), ("y", Value::Int(100))],
                        children: vec![],
                    });
                    group.children.push(Node {
                        name: "templeCrackedBlock",
                        attributes: vec![
                            ("x", Value::Int(65)),
                            ("y", Value::Int(75)),
                            ("width", Value::Int(20)),
                            ("height", Value::Int(50)),
                        ],
                        children: vec![],
                    });
                    group.children.push(Node {
                        name: "templeMirrorPortal",
                        attributes: vec![("x", Value::Int(160)), ("y", Value::Int(83))],
                        children: vec![],
                    });
                    group
                },
            ],
        };
        let map = Map {
            name: "5-MirrorTemple",
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: vec![room("lvl_b-16"), room("lvl_b-15"), room("lvl_void")],
                }],
            },
        };
        let actor = |x| NormalLocomotion {
            horizontal: PixelAxis::new(x),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(109), 0.0),
        };
        let tops = |run: &RoomRun| {
            let mut rows = run.temple_passage_markers().collect::<Vec<_>>();
            rows.sort_unstable();
            rows.into_iter().map(|r| r[1]).collect::<Vec<_>>()
        };
        let drive = |run: &mut RoomRun, dash, stop_at_press| {
            for tick in 0..65 {
                let t = tops(run);
                run.step_with_dash_buttons_lifecycle(
                    &map,
                    RoomInput {
                        direction: Direction::Neutral,
                        jump_held: false,
                    },
                    GripInput {
                        held: false,
                        motion: ClimbMotion::Down,
                    },
                    DashButtons {
                        ordinary: DashInput {
                            pressed: dash && tick == 0,
                            held: dash && tick < 8,
                        },
                        crouch: DashInput::default(),
                    },
                )
                .unwrap();
                // Either button already rests on the backing floor at contact.
                if t != tops(run) {
                    let expected_y = if dash {
                        136
                    } else {
                        run.temple_b16_floor_switches
                            .iter()
                            .flatten()
                            .find(|switch| {
                                switch.rest.supports(run.actor.horizontal.position(), 128)
                            })
                            .unwrap()
                            .marker()
                            .top
                    };
                    assert_eq!(run.actor.vertical.axis.position(), expected_y);
                    assert_eq!(run.actor.vertical.speed, 0.0);
                    if dash && stop_at_press {
                        break;
                    }
                }
            }
        };
        for (x, dash, marker_y, end_y) in [
            (40, true, [134, 128], 136),
            (40, false, [130, 128], 130),
            (54, true, [128, 128], 136),
            (280, true, [128, 134], 136),
            (280, false, [128, 130], 130),
            (294, true, [128, 128], 136),
        ] {
            let mut run = RoomRun::load(&map, "lvl_b-16", actor(x)).unwrap();
            run.enable_ordinary_dash();
            drive(&mut run, dash, false);
            assert_eq!(tops(&run), marker_y);
            assert_eq!(run.actor.vertical.axis.position(), end_y);
        }
        for slot in 0..2 {
            let mut one = RoomRun::load(&map, "lvl_b-16", actor(40)).unwrap();
            one.temple_b16_floor_switches[slot]
                .as_mut()
                .unwrap()
                .pressed = true;
            for _ in 0..100 {
                one.advance_b16_curtain();
            }
            assert_eq!(one.collision.temple_passage_solids[B16_CURTAIN_SLOT], None);
        }
        let mut both = RoomRun::load(&map, "lvl_b-16", actor(40)).unwrap();
        both.enable_ordinary_dash();
        drive(&mut both, true, false);
        assert_eq!(tops(&both), [134, 128]);
        both.actor = actor(280);
        drive(&mut both, true, true);
        assert_eq!(tops(&both), [134, 134]);
        let mut remain = B16_CURTAIN_DELAY - both.temple_b16_curtain.as_ref().unwrap().paired_ticks;
        assert!(remain > 0);
        while remain > 1 {
            both.advance_b16_curtain();
            remain -= 1;
            assert_eq!(both.collision.temple_passage_solids[B16_CURTAIN_SLOT], None);
        }
        both.advance_b16_curtain();
        assert_eq!(
            both.collision.temple_passage_solids[B16_CURTAIN_SLOT],
            Some(SolidRect {
                left: 90,
                top: 116,
                right: 230,
                bottom: 128
            })
        );
        assert!(both
            .collision
            .blocks_standing(CollisionProbe::Down, 160, 117));
        let pass = |x, vx| NormalLocomotion {
            horizontal: PixelAxis::new(x),
            horizontal_speed: vx,
            vertical: NormalVertical::new(PixelAxis::new(116), 0.0),
        };
        both.actor = pass(224, 0.0);
        both.observe_b16_scene_entry(pass(226, -60.0));
        assert!(!both.mirror_b16_scene_locked());
        both.actor = pass(221, -90.0);
        both.observe_b16_scene_entry(pass(223, -90.0));
        assert!(both.mirror_b16_scene_locked());
        let mut stops = Vec::new();
        let mut previous = None;
        for _ in 0..270 {
            both.step_b16_scene_lead(RoomInput {
                direction: Direction::Right,
                jump_held: true,
            })
            .unwrap();
            let phase = both.temple_b16_curtain.as_ref().unwrap().lead;
            if matches!(phase, MirrorLead::Pause(..))
                && !matches!(previous, Some(MirrorLead::Pause(..)))
            {
                stops.push(both.actor.horizontal.position());
                assert_eq!(both.actor.horizontal_speed, 0.0);
            }
            previous = Some(phase);
        }
        assert_eq!(stops.len(), 4);
        for (observed, expected) in stops.into_iter().zip([160, 144, 176, 160]) {
            assert!(observed.abs_diff(expected) <= 1);
        }
        assert_eq!(both.actor.horizontal_speed, 0.0);
        assert_eq!(both.actor.vertical.axis.position(), 116);
        assert!(both.mirror_b16_scene_locked());
        assert!(both.mirror_b16_void_room(&map).unwrap().is_none());
        for _ in 0..1000 {
            both.step_b16_scene_lead(RoomInput {
                direction: Direction::Right,
                jump_held: true,
            })
            .unwrap();
        }
        let mut void = both.mirror_b16_void_room(&map).unwrap().unwrap();
        assert_eq!(void.name, "lvl_void");
        assert_eq!(void.actor.horizontal.position(), 20);
        let parked = void.actor;
        let seeker = void.temple_void.as_ref().unwrap();
        assert_eq!(
            (seeker.age, seeker.x.position(), seeker.y.position()),
            (0, 100, 100)
        );
        let input = |direction| RoomInput {
            direction,
            jump_held: true,
        };
        let grip = |motion| GripInput {
            held: false,
            motion,
        };
        for _ in 0..509 {
            void.step_with_dash_buttons_lifecycle(
                &map,
                input(Direction::Right),
                grip(ClimbMotion::Down),
                DashButtons::default(),
            )
            .unwrap();
        }
        let seeker = void.temple_void.as_ref().unwrap();
        assert!(!seeker.active());
        assert_eq!(seeker.speed, [0.0; 2]);
        assert_eq!(seeker.x, PixelAxis::new(100));
        assert_eq!(seeker.y, PixelAxis::new(100));

        void.step_temple_void(input(Direction::Right), grip(ClimbMotion::Down), false)
            .unwrap();
        let seeker = void.temple_void.as_ref().unwrap();
        assert!(seeker.active());
        assert!((seeker.x.remainder() - 0.1178516).abs() < 0.000001);
        assert_eq!(seeker.x, seeker.y);
        for _ in 1..16 {
            void.step_temple_void(input(Direction::Right), grip(ClimbMotion::Down), false)
                .unwrap();
        }
        let seeker = void.temple_void.as_ref().unwrap();
        assert!((seeker.speed[0] - 84.852_81).abs() < 0.0001);
        assert_eq!(seeker.speed[0], seeker.speed[1]);
        void.step_temple_void(input(Direction::Neutral), grip(ClimbMotion::Down), false)
            .unwrap();
        let seeker = void.temple_void.as_ref().unwrap();
        assert!((seeker.speed[0] - 73.340_6).abs() < 0.0001);
        assert!((seeker.speed[1] - 89.436_22).abs() < 0.0001);

        let mut hit = false;
        for _ in 0..44 {
            hit |= void
                .step_temple_void(input(Direction::Neutral), grip(ClimbMotion::Down), false)
                .unwrap()
                .motion
                .blocked_y;
        }
        let seeker = void.temple_void.as_ref().unwrap();
        assert!(hit);
        assert_eq!(seeker.y.position(), 131);
        assert_eq!(void.actor, parked);

        let mut dash = both.mirror_b16_void_room(&map).unwrap().unwrap();
        let pressed = DashButtons {
            ordinary: DashInput {
                pressed: true,
                held: true,
            },
            crouch: DashInput::default(),
        };
        let row = |run: &mut RoomRun, heading, button| {
            run.step_with_dash_buttons_lifecycle(
                &map,
                input(heading),
                GripInput::default(),
                button,
            )
            .unwrap();
        };
        for _ in 0..509 {
            row(&mut dash, Direction::Right, pressed);
        }
        let seeker = dash.temple_void.as_ref().unwrap();
        assert!(seeker.dash == SeekerDash::Unused && !seeker.active());
        row(&mut dash, Direction::Right, pressed);
        let seeker = dash.temple_void.as_ref().unwrap();
        assert!(seeker.dash == SeekerDash::Free && seeker.active());
        assert_eq!(seeker.speed, [400.0, 0.0]);
        assert_eq!(seeker.x.position(), 107);
        for _ in 0..20 {
            row(&mut dash, Direction::Right, DashButtons::default());
        }
        let seeker = dash.temple_void.as_ref().unwrap();
        assert!((seeker.speed[0] - 156.666_4).abs() < 0.002);
        for _ in 0..20 {
            row(&mut dash, Direction::Neutral, DashButtons::default());
        }
        let seeker = dash.temple_void.as_ref().unwrap();
        assert_eq!(seeker.speed, [0.0; 2]);
        assert_eq!(seeker.x.position(), 215);
        assert_eq!(dash.actor, parked);

        for (delay, accepted) in [(2, false), (18, false), (19, true), (45, true)] {
            let mut repeat = both.mirror_b16_void_room(&map).unwrap().unwrap();
            for _ in 0..509 {
                row(&mut repeat, Direction::Neutral, DashButtons::default());
            }
            row(&mut repeat, Direction::Right, pressed);
            for _ in 1..delay {
                let heading = if delay == 45 {
                    Direction::Neutral
                } else {
                    Direction::Right
                };
                row(&mut repeat, heading, DashButtons::default());
            }
            row(&mut repeat, Direction::Left, pressed);
            let seeker = repeat.temple_void.as_ref().unwrap();
            let expected = if accepted {
                -400.0
            } else {
                400.0 - 800.0 * REFERENCE_DT * delay as f32
            };
            assert!((seeker.speed[0] - expected).abs() < 0.002, "{delay}");
            if !accepted {
                row(&mut repeat, Direction::Left, DashButtons::default());
                assert!(repeat.temple_void.as_ref().unwrap().speed[0] > 0.0);
            }
            if delay == 18 {
                row(&mut repeat, Direction::Left, DashButtons::default());
                assert_eq!(repeat.temple_void.as_ref().unwrap().speed[0], 120.0);
            }
            assert_eq!(repeat.actor, parked);
        }

        let mut contact = both.mirror_b16_void_room(&map).unwrap().unwrap();
        for _ in 0..550 {
            row(&mut contact, Direction::Left, DashButtons::default());
        }
        let seeker = contact.temple_void.as_ref().unwrap();
        assert_eq!(seeker.x.position(), 90);
        assert_eq!(seeker.cracks.len(), 1);
        assert!(seeker.rebound.is_none());
        row(&mut contact, Direction::Left, pressed);
        let seeker = contact.temple_void.as_ref().unwrap();
        assert_eq!(seeker.x, PixelAxis::new(90));
        assert!(seeker.cracks.is_empty());
        assert!(seeker.dash == SeekerDash::Contact);
        for _ in 0..9 {
            row(&mut contact, Direction::Left, DashButtons::default());
            assert_eq!(contact.temple_void.as_ref().unwrap().x, PixelAxis::new(90));
        }
        row(&mut contact, Direction::Left, DashButtons::default());
        let seeker = contact.temple_void.as_ref().unwrap();
        assert_eq!(seeker.x.position(), 95);
        assert!((seeker.speed[0] - 306.666_6).abs() < 0.002);
        for _ in 0..85 {
            row(&mut contact, Direction::Left, DashButtons::default());
        }
        assert!(contact.temple_void.as_ref().unwrap().x.position() < 90);
        assert_eq!(contact.actor, parked);

        for (delay, expected) in [(27, 80.0), (28, -400.0)] {
            let mut recharge = both.mirror_b16_void_room(&map).unwrap().unwrap();
            for _ in 0..550 {
                row(&mut recharge, Direction::Left, DashButtons::default());
            }
            row(&mut recharge, Direction::Left, pressed);
            for _ in 1..delay {
                row(&mut recharge, Direction::Left, DashButtons::default());
            }
            row(&mut recharge, Direction::Left, pressed);
            let seeker = recharge.temple_void.as_ref().unwrap();
            assert!((seeker.speed[0] - expected).abs() < 0.002, "{delay}");
            assert_eq!(recharge.actor, parked);
        }

        // The carried fractional pixel must not change the rate until a
        // new whole pixel is reached, when the next update picks it up.
        let mut near = both.mirror_b16_void_room(&map).unwrap().unwrap();
        let state = near.temple_void.as_mut().unwrap();
        state.age = VOID_STEERING_TICK;
        state.x = PixelAxis::from_snapshot(220, 0.49).unwrap();
        state.y = PixelAxis::new(376);
        let mut speed = 0.0;
        for previous in [220, 221] {
            let dt = seeker_step_delta([previous, 376], [20, 376]);
            speed += 600.0 * dt;
            near.step_temple_void(input(Direction::Right), GripInput::default(), false)
                .unwrap();
            let state = near.temple_void.as_ref().unwrap();
            assert_eq!(state.speed[0], speed);
            assert_eq!(state.x.position(), 221);
        }
        assert_eq!(near.actor, parked);

        let mut reload = RoomRun::load(&map, "lvl_b-16", actor(40)).unwrap();
        reload.inherit_temple_gate(&both);
        assert_eq!(
            reload.collision.temple_passage_solids[B16_CURTAIN_SLOT],
            None
        );
        assert_eq!(reload.temple_b16_curtain.as_ref().unwrap().paired_ticks, 0);
        assert_eq!(tops(&reload), [128, 128]);
        let other = RoomRun::load(&map, "lvl_b-15", actor(40)).unwrap();
        assert_eq!(other.temple_passage_markers().count(), 0);
    }

    #[test]
    fn void_step_delta_clamps_both_ends_and_uses_euclidean_distance() {
        let parked = [12, 88];
        assert_eq!(seeker_step_delta([232, 88], parked), REFERENCE_DT);
        assert_eq!(seeker_step_delta([300, 88], parked), REFERENCE_DT);
        assert_eq!(seeker_step_delta(parked, parked), REFERENCE_DT * 0.5);
        assert_eq!(seeker_step_delta([72, 88], parked), REFERENCE_DT * 0.5);
        assert_eq!(seeker_step_delta([96, 200], parked), REFERENCE_DT * 0.75);
    }

    #[test]
    fn b16_floor_weight_depresses_and_releases_at_observed_whole_pixels() {
        let mut button = TempleFloorButton {
            rest: SolidRect {
                left: 0,
                top: 16,
                right: 16,
                bottom: 24,
            },
            pressed: false,
            weight: 0.0,
            weight_speed: 0.0,
        };
        for top in [16, 16, 16, 17, 17, 17, 18, 18, 18] {
            button.advance_weight(true);
            assert_eq!(button.marker().top, top);
            assert_eq!(button.marker().bottom, top + 8);
        }
        for top in [18, 18, 18, 17, 17, 17, 16, 16, 16] {
            button.advance_weight(false);
            assert_eq!(button.marker().top, top);
        }
        assert!(!button.pressed);
        assert_eq!(button.marker(), button.rest);
    }

    #[test]
    fn separate_floor_switches_do_not_open_each_other_after_a_handoff() {
        let room = |name| Node {
            name: "level",
            attributes: vec![
                ("name", Value::Text(name)),
                ("x", Value::Int(0)),
                ("y", Value::Int(0)),
                ("width", Value::Int(160)),
                ("height", Value::Int(96)),
            ],
            children: vec![
                Node {
                    name: "solids",
                    attributes: vec![("innerText", Value::Text("0".repeat(20).into()))],
                    children: vec![],
                },
                Node {
                    name: "entities",
                    attributes: vec![],
                    children: vec![
                        Node {
                            name: "dashSwitchV",
                            attributes: vec![
                                ("x", Value::Int(48)),
                                ("y", Value::Int(40)),
                                ("ceiling", Value::Bool(false)),
                                ("persistent", Value::Bool(true)),
                            ],
                            children: vec![],
                        },
                        Node {
                            name: "templeGate",
                            attributes: vec![
                                ("x", Value::Int(96)),
                                ("y", Value::Int(32)),
                                ("height", Value::Int(32)),
                                ("type", Value::Text("NearestSwitch".into())),
                            ],
                            children: vec![],
                        },
                    ],
                },
            ],
        };
        let map = Map {
            name: "5-MirrorTemple",
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: vec![room("lvl_a-08".into()), room("lvl_b-00".into())],
                }],
            },
        };
        let actor = NormalLocomotion {
            horizontal: PixelAxis::new(56),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(40), 0.0),
        };
        for (start, other) in [("lvl_a-08", "lvl_b-00"), ("lvl_b-00", "lvl_a-08")] {
            let mut first = RoomRun::load(&map, start, actor).unwrap();
            first.press_temple_floor_switch(actor);
            for _ in 0..OPEN_TICKS {
                first.advance_temple_gate();
            }
            assert_eq!(first.temple_passage_markers().count(), 0);

            let mut next = RoomRun::load(&map, other, actor).unwrap();
            next.inherit_temple_gate(&first);
            assert_eq!(next.temple_passage_markers().count(), 2);

            let mut back = RoomRun::load(&map, start, actor).unwrap();
            back.inherit_temple_gate(&next);
            assert_eq!(back.temple_passage_markers().count(), 0);
        }
    }
}
