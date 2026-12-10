//! Measured outside entrance walk for the base-game Epilogue.
//!
//! The chapter entry may enable this once at its authored outside spawn.
//! It is not a general room-entry effect: reentering outside from the bridge
//! must not replay it. Terrain, camera, animation and chapter flow belong to
//! the caller.

use super::{Bounds, REFERENCE_DT};
use crate::{
    locomotion::NormalLocomotion,
    map::{Map, Node, Value},
    movement::PixelAxis,
    room_collision::{coord, SolidRect},
    terrain::TerrainError,
    vertical::NormalVertical,
};

const CABIN_WALK_SPEED: f32 = -44.8;
const CABIN_DOOR_WAIT: u8 = 45;
const CABIN_INSIDE_WALK_WAIT: u8 = 62;
const CABIN_INSIDE_WALK_ADVANCE: i32 = 16;
const CABIN_INSIDE_WALK_SPEED: f32 = 64.0;
const CABIN_INSIDE_WALK_ACCEL: f32 = 1000.0;
const CABIN_INSIDE_TEXTBOX_WAIT: u8 = 19;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CabinPhase {
    Watching,
    FirstStep,
    Walking,
    Waiting(u8),
    Transfer,
    Arrived(i32),
    Settle(i32),
    InsideHold { age: u8, target: i32 },
    InsideWalk(i32),
    InsideSettled(u8),
    InsideBlocked,
    InsideTextbox,
}

/// First cabin walk, room arrival, and the first inside textbox cue.
/// Textbox control belongs to the preview; the authored cabin pose is local.
#[derive(Clone, Copy)]
pub(super) struct CabinDoor {
    trigger: SolidRect,
    phase: CabinPhase,
    granny_x: Option<i32>,
    oshiro_entered: bool,
}

impl CabinDoor {
    pub(super) fn load(room: &Node<'_>, bounds: Bounds) -> Result<Option<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid Epilogue cabin door trigger");
        let mut triggers = room
            .children
            .iter()
            .filter(|node| node.name == "triggers")
            .flat_map(|node| &node.children)
            .filter(|node| {
                node.name == "eventTrigger"
                    && node.attributes.iter().any(|(key, value)| {
                        *key == "event"
                            && matches!(value, Value::Text(event) if event == "ch8_door")
                    })
            });
        let Some(node) = triggers.next() else {
            return Ok(None);
        };
        if triggers.next().is_some() {
            return Err(BAD);
        }
        let left = coord(node, "x")
            .and_then(|x| bounds.left.checked_add(x))
            .ok_or(BAD)?;
        let top = coord(node, "y")
            .and_then(|y| bounds.top.checked_add(y))
            .ok_or(BAD)?;
        let right = coord(node, "width")
            .filter(|&w| w > 0)
            .and_then(|w| left.checked_add(w))
            .ok_or(BAD)?;
        let bottom = coord(node, "height")
            .filter(|&h| h > 0)
            .and_then(|h| top.checked_add(h))
            .ok_or(BAD)?;
        Ok(Some(Self {
            trigger: SolidRect {
                left,
                top,
                right,
                bottom,
            },
            phase: CabinPhase::Watching,
            granny_x: None,
            oshiro_entered: false,
        }))
    }

    pub(super) fn overlaps(self, x: i32, feet: i32, height: i32) -> bool {
        !self.locked()
            && self.trigger.overlaps(
                x.saturating_sub(4),
                feet.saturating_sub(height),
                x.saturating_add(4),
                feet,
            )
    }

    pub(super) fn locked(self) -> bool {
        self.phase != CabinPhase::Watching
    }

    pub(super) fn lock(&mut self) {
        if self.phase == CabinPhase::Watching {
            self.phase = CabinPhase::FirstStep;
        }
    }

    pub(super) fn can_transfer(self) -> bool {
        self.phase == CabinPhase::Transfer
    }

    pub(super) fn begin_inside(mut self, spawn_y: i32) -> Self {
        self.phase = CabinPhase::Arrived(spawn_y);
        self
    }

    fn authored_granny(room: &Node<'_>, bounds: Bounds) -> Option<i32> {
        let mut granny = room
            .children
            .iter()
            .filter(|node| node.name == "entities")
            .flat_map(|node| &node.children)
            .filter(|node| {
                node.name == "npc"
                    && node.attributes.iter().any(|(key, value)| {
                        *key == "npc"
                            && matches!(value, Value::Text(name) if name == "granny_08_inside")
                    })
            });
        granny
            .next()
            .filter(|_| granny.next().is_none())
            .and_then(|node| coord(node, "x"))
            .and_then(|x| bounds.left.checked_add(x))
            .filter(|&x| (bounds.left..bounds.right).contains(&x))
    }

    fn oshiro_enters(
        &mut self,
        actor: &mut NormalLocomotion,
        granny_before: i32,
        bounds: Bounds,
    ) -> Option<i32> {
        if self.oshiro_entered
            || !self.textbox_ready()
            || actor.horizontal_speed != 0.0
            || actor.vertical.speed != 0.0
        {
            return None;
        }
        let x = granny_before.checked_add(8)?;
        let granny_x = actor.horizontal.position().checked_add(8)?;
        let valid = bounds.left..bounds.right;
        if !valid.contains(&x) || !valid.contains(&granny_x) {
            return None;
        }
        actor.horizontal = PixelAxis::from_snapshot(x, actor.horizontal.remainder())?;
        self.granny_x = Some(granny_x);
        self.oshiro_entered = true;
        Some(granny_x)
    }

    pub(super) fn inside_locked(self) -> bool {
        matches!(
            self.phase,
            CabinPhase::InsideHold { .. }
                | CabinPhase::InsideWalk(_)
                | CabinPhase::InsideSettled(_)
                | CabinPhase::InsideBlocked
                | CabinPhase::InsideTextbox
        )
    }

    pub(super) fn textbox_ready(self) -> bool {
        self.phase == CabinPhase::InsideTextbox
    }

    pub(super) fn advance(
        &mut self,
        actor: &mut NormalLocomotion,
        blocked_x: impl FnMut(i32) -> bool,
    ) -> Result<(), TerrainError> {
        const BAD: TerrainError = TerrainError("invalid Epilogue cabin motion");
        match self.phase {
            CabinPhase::FirstStep | CabinPhase::Walking => {
                let speed = if self.phase == CabinPhase::FirstStep {
                    // Settle the approach's residual velocity for its last step
                    // before exposing the pace of the scripted walk.
                    (actor.horizontal_speed.min(0.0) + 1000.0 * REFERENCE_DT).min(0.0)
                } else {
                    CABIN_WALK_SPEED
                };
                let step = actor
                    .horizontal
                    .advance_until_blocked(speed * REFERENCE_DT, blocked_x)
                    .ok_or(BAD)?;
                if step.blocked {
                    actor.horizontal_speed = 0.0;
                    return Ok(());
                }
                (self.phase, actor.horizontal_speed) =
                    if actor.horizontal.position() <= self.trigger.left {
                        (CabinPhase::Waiting(0), 0.0)
                    } else {
                        (CabinPhase::Walking, CABIN_WALK_SPEED)
                    };
            }
            CabinPhase::Waiting(age) if age + 1 == CABIN_DOOR_WAIT => {
                self.phase = CabinPhase::Transfer
            }
            CabinPhase::Waiting(age) => self.phase = CabinPhase::Waiting(age + 1),
            CabinPhase::Arrived(y) => {
                // In the arrival scene one settling step appears before the
                // authored inside pose is restored and again owned by script.
                actor.vertical.speed = 900.0 * REFERENCE_DT;
                actor
                    .vertical
                    .axis
                    .advance(actor.vertical.speed * REFERENCE_DT)
                    .ok_or(BAD)?;
                self.phase = CabinPhase::Settle(y);
            }
            CabinPhase::Settle(y) => {
                actor.vertical = NormalVertical::new(PixelAxis::new(y), 0.0);
                let target = actor
                    .horizontal
                    .position()
                    .checked_add(CABIN_INSIDE_WALK_ADVANCE)
                    .ok_or(BAD)?;
                self.phase = CabinPhase::InsideHold { age: 0, target };
            }
            CabinPhase::InsideHold { age, target } => {
                if age + 1 == CABIN_INSIDE_WALK_WAIT {
                    // This update exposes speed; horizontal movement starts
                    // on the next update using that previous speed.
                    actor.horizontal_speed = CABIN_INSIDE_WALK_ACCEL * REFERENCE_DT;
                    self.phase = CabinPhase::InsideWalk(target);
                } else {
                    self.phase = CabinPhase::InsideHold {
                        age: age + 1,
                        target,
                    };
                }
            }
            CabinPhase::InsideWalk(target) => {
                let step = actor
                    .horizontal
                    .advance_until_blocked(actor.horizontal_speed * REFERENCE_DT, blocked_x)
                    .ok_or(BAD)?;
                if step.blocked {
                    // An obstructed hull did not reach the authored walk
                    // endpoint. Keep controls locked and do not cue dialogue.
                    actor.horizontal_speed = 0.0;
                    self.phase = CabinPhase::InsideBlocked;
                } else if actor.horizontal.position() >= target {
                    actor.horizontal_speed = 0.0;
                    self.phase = CabinPhase::InsideSettled(0);
                } else {
                    actor.horizontal_speed = (actor.horizontal_speed
                        + CABIN_INSIDE_WALK_ACCEL * REFERENCE_DT)
                        .min(CABIN_INSIDE_WALK_SPEED);
                }
            }
            CabinPhase::InsideSettled(age) if age + 1 == CABIN_INSIDE_TEXTBOX_WAIT => {
                self.phase = CabinPhase::InsideTextbox;
            }
            CabinPhase::InsideSettled(age) => self.phase = CabinPhase::InsideSettled(age + 1),
            CabinPhase::Watching
            | CabinPhase::Transfer
            | CabinPhase::InsideBlocked
            | CabinPhase::InsideTextbox => (),
        }
        Ok(())
    }
}

impl super::RoomRun {
    /// Apply the cabin's first scripted reposition once, using the local NPC marker.
    pub fn dispatch_epilogue_oshiro_enters(&mut self, map: &Map<'_>) -> Option<i32> {
        if (map.name, self.name.as_str()) != ("8-Epilogue", "lvl_inside") {
            return None;
        }
        let room = Self::find_room(map, &self.name).ok()?;
        let granny = CabinDoor::authored_granny(room, self.bounds)?;
        self.epilogue_cabin
            .as_mut()?
            .oshiro_enters(&mut self.actor, granny, self.bounds)
    }
}

const APPROACH_OFFSET: i32 = 40;
const HOLD_UPDATES: u8 = 19;
const WALK_UPDATES: u8 = 36;
const SETTLE_AT: u8 = HOLD_UPDATES + WALK_UPDATES + 1;
const RELEASE_AT: u8 = SETTLE_AT + 13;
const WALK_STEP: f32 = 64.0 / 60.0;

/// One authored overwrite of the player position while ordinary motion is
/// suspended. The last overwrite returns control for the following update.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct EpilogueIntroFrame {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) carry_x: f32,
    pub(crate) released: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct EpilogueIntro {
    age: u8,
    x: f32,
    y: i32,
}

impl EpilogueIntro {
    /// Start just outside the east edge of the opening room. The script brings
    /// the actor back to its authored spawn. The caller must not run a room
    /// transition while this controller is active.
    pub(crate) fn new(outside_spawn: [i32; 2]) -> Option<Self> {
        let start = outside_spawn[0].checked_add(APPROACH_OFFSET)?;
        // Leave room for the fractional endpoint just left of the spawn.
        outside_spawn[0].checked_sub(1)?;
        let x = start as f32;
        // The script needs fractional world positions, not large coordinates
        // rounded to whole floats before the first movement.
        if x.abs() >= (1 << 23) as f32 {
            return None;
        }
        Some(Self {
            age: 0,
            x,
            y: outside_spawn[1],
        })
    }

    pub(crate) fn advance(&mut self) -> Option<EpilogueIntroFrame> {
        if self.age == RELEASE_AT {
            return None;
        }
        self.age += 1;
        if self.age > HOLD_UPDATES && self.age < SETTLE_AT {
            // The original accumulates in world-space f32 at the fixed 60 Hz
            // intro step. It is not the normal traction/velocity update.
            self.x -= WALK_STEP;
        } else if self.age == SETTLE_AT {
            self.x -= 2.0;
        }
        Some(self.frame())
    }

    pub(crate) fn frame(self) -> EpilogueIntroFrame {
        let pixel = self.x.round_ties_even();
        EpilogueIntroFrame {
            x: pixel as i32,
            y: self.y,
            carry_x: self.x - pixel,
            released: self.age == RELEASE_AT,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cabin_event_uses_authored_bounds_and_strict_hull_contact_once() {
        let marker = |event: &'static str| Node {
            name: "eventTrigger",
            attributes: vec![
                ("event", Value::Text(event.into())),
                ("x", Value::Byte(20)),
                ("y", Value::Byte(32)),
                ("width", Value::Byte(16)),
                ("height", Value::Byte(24)),
            ],
            children: vec![],
        };
        let mut room = Node {
            name: "level",
            attributes: vec![],
            children: vec![Node {
                name: "triggers",
                attributes: vec![],
                children: vec![marker("other")],
            }],
        };
        let bounds = Bounds {
            left: -64,
            top: -32,
            right: 0,
            bottom: 32,
        };
        assert!(CabinDoor::load(&room, bounds).unwrap().is_none());
        room.children[0].children.push(marker("ch8_door"));
        let mut door = CabinDoor::load(&room, bounds).unwrap().unwrap();
        assert!(!door.overlaps(-24, 24, 11)); // Just touches the east face.
        assert!(!door.overlaps(-26, 0, 11)); // Feet just touch the top.
        assert!(door.overlaps(-25, 24, 11));
        door.lock();
        assert!(door.locked() && !door.overlaps(-25, 24, 11));
        room.children[0].children.push(marker("ch8_door"));
        assert!(CabinDoor::load(&room, bounds).is_err());
    }

    #[test]
    fn cabin_stop_obeys_authored_edge_then_inside_locks_once() {
        let target = -20;
        let mut door = CabinDoor {
            trigger: SolidRect {
                left: target,
                top: -20,
                right: 12,
                bottom: 0,
            },
            phase: CabinPhase::Watching,
            granny_x: None,
            oshiro_entered: false,
        };
        let mut actor = NormalLocomotion {
            horizontal: PixelAxis::new(-8),
            horizontal_speed: -55.0,
            vertical: NormalVertical::new(PixelAxis::new(0), 0.0),
        };
        door.lock();
        for _ in 0..50 {
            if door.phase == CabinPhase::Waiting(0) {
                break;
            }
            door.advance(&mut actor, |_| false).unwrap();
        }
        assert!(door.phase == CabinPhase::Waiting(0));
        assert_eq!(actor.horizontal.position(), target);
        assert_eq!(actor.horizontal_speed, 0.0);
        let parked = actor;
        for _ in 1..CABIN_DOOR_WAIT {
            door.advance(&mut actor, |_| false).unwrap();
            assert!(!door.can_transfer() && actor == parked);
        }
        door.advance(&mut actor, |_| false).unwrap();
        assert!(door.can_transfer());
        let spawn_y = -36;
        actor.vertical = NormalVertical::new(PixelAxis::new(spawn_y), 0.0);
        let mut inside = door.begin_inside(spawn_y);
        assert!(!inside.can_transfer() && !inside.inside_locked());
        inside.advance(&mut actor, |_| false).unwrap();
        assert!(actor.vertical.axis.remainder() > 0.0 && !inside.inside_locked());
        inside.advance(&mut actor, |_| false).unwrap();
        assert!(inside.inside_locked());
        assert_eq!(
            actor.vertical,
            NormalVertical::new(PixelAxis::new(spawn_y), 0.0)
        );
        inside.advance(&mut actor, |_| false).unwrap();
        assert!(inside.inside_locked() && !inside.can_transfer());

        let mut blocked = CabinDoor {
            phase: CabinPhase::FirstStep,
            granny_x: None,
            oshiro_entered: false,
            ..door
        };
        let mut blocked_actor = NormalLocomotion {
            horizontal: PixelAxis::new(-8),
            horizontal_speed: -55.0,
            ..parked
        };
        for _ in 0..80 {
            blocked.advance(&mut blocked_actor, |_| true).unwrap();
            assert!(!blocked.can_transfer());
        }
        assert_eq!(blocked_actor.horizontal.position(), -8);
    }

    fn inside_fixture() -> (CabinDoor, NormalLocomotion) {
        let door = CabinDoor {
            trigger: SolidRect {
                left: -20,
                top: -20,
                right: 12,
                bottom: 0,
            },
            phase: CabinPhase::Settle(-16),
            granny_x: None,
            oshiro_entered: false,
        };
        let actor = NormalLocomotion {
            horizontal: PixelAxis::new(-680),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(-16), 0.0),
        };
        (door, actor)
    }

    #[test]
    fn oshiro_reposition_requires_locked_cabin_and_swaps_once_without_velocity() {
        let (mut door, mut actor) = inside_fixture();
        let bounds = Bounds {
            left: -800,
            right: -480,
            top: -176,
            bottom: 8,
        };
        actor.horizontal = PixelAxis::from_snapshot(-664, -0.466_63).unwrap();
        let before = actor;
        assert_eq!(door.oshiro_enters(&mut actor, -608, bounds), None);
        door.phase = CabinPhase::InsideTextbox;
        assert_eq!(door.oshiro_enters(&mut actor, -480, bounds), None);
        actor.horizontal_speed = 1.0;
        assert_eq!(door.oshiro_enters(&mut actor, -608, bounds), None);
        actor.horizontal_speed = 0.0;
        assert_eq!(actor, before);
        assert_eq!(door.oshiro_enters(&mut actor, -608, bounds), Some(-656));
        assert_eq!(actor.horizontal.position(), -600);
        assert_eq!(actor.horizontal.remainder(), before.horizontal.remainder());
        assert_eq!(actor.horizontal_speed, 0.0);
        assert_eq!(actor.vertical, before.vertical);
        assert!(door.inside_locked() && door.textbox_ready());
        assert_eq!(door.oshiro_enters(&mut actor, -608, bounds), None);
    }

    #[test]
    fn inside_walk_exposes_speed_before_motion_and_waits_at_the_stop() {
        let (mut door, mut actor) = inside_fixture();
        door.advance(&mut actor, |_| false).unwrap(); // Second lock.
        assert!(door.inside_locked());
        for _ in 1..62 {
            door.advance(&mut actor, |_| false).unwrap();
            assert_eq!(actor.horizontal, PixelAxis::new(-680));
            assert_eq!(actor.horizontal_speed, 0.0);
            assert!(!door.textbox_ready());
        }
        door.advance(&mut actor, |_| false).unwrap();
        assert_eq!(actor.horizontal, PixelAxis::new(-680));
        assert_eq!(actor.horizontal_speed, 16.666_698);
        door.advance(&mut actor, |_| false).unwrap();
        assert!((actor.horizontal.remainder() - 0.277_778_86).abs() < 1e-8);
        assert_eq!(actor.horizontal_speed, 33.333_397);
        for _ in 64..=65 {
            door.advance(&mut actor, |_| false).unwrap();
        }
        assert_eq!(actor.horizontal_speed, 64.0);
        for _ in 66..=78 {
            door.advance(&mut actor, |_| false).unwrap();
            assert!(door.inside_locked() && !door.can_transfer() && !door.textbox_ready());
        }
        assert_eq!(actor.horizontal.position(), -664);
        assert!((actor.horizontal.remainder() + 0.466_633_08).abs() < 1e-8);
        assert_eq!(actor.horizontal_speed, 0.0);
        let parked = actor;
        for after_stop in 1..=90 {
            door.advance(&mut actor, |_| panic!("parked hull must not sweep"))
                .unwrap();
            assert_eq!(actor, parked);
            assert_eq!(door.textbox_ready(), after_stop >= 19);
        }
    }

    #[test]
    fn inside_obstruction_does_not_cue_the_textbox() {
        let (mut door, mut actor) = inside_fixture();
        door.advance(&mut actor, |_| false).unwrap();
        for _ in 0..200 {
            door.advance(&mut actor, |x| x >= -670).unwrap();
            assert!(actor.horizontal.position() < -670);
            assert!(door.inside_locked() && !door.can_transfer() && !door.textbox_ready());
        }
        assert!(door.phase == CabinPhase::InsideBlocked);
        assert_eq!(actor.horizontal_speed, 0.0);
    }

    fn world_x(row: EpilogueIntroFrame) -> f32 {
        row.x as f32 + row.carry_x
    }

    #[test]
    fn outside_hold_walk_settle_and_control_boundary() {
        let mut intro = EpilogueIntro::new([136, 40]).unwrap();
        let rows: Vec<_> = std::iter::from_fn(|| intro.advance()).collect();
        assert_eq!(rows.len(), 69);
        assert!(rows[..19].iter().all(|&row| world_x(row) == 176.0));
        assert_eq!(world_x(rows[19]).to_bits(), 174.933_33_f32.to_bits());
        assert_eq!(world_x(rows[54]).to_bits(), 137.600_04_f32.to_bits());
        assert_eq!(world_x(rows[55]).to_bits(), 135.600_04_f32.to_bits());
        assert!(rows[55..]
            .iter()
            .all(|&row| world_x(row) == world_x(rows[55])));
        assert!(rows.iter().all(|row| row.y == 40));
        assert!(rows[..68].iter().all(|row| !row.released));
        assert!(rows[68].released);
        assert_eq!(rows[68].x, 136);
        assert!(rows[68].carry_x < 0.0);
        // Handoff is a one-shot edge; idle updates cannot begin it again.
        assert_eq!(intro.advance(), None);
        assert_eq!(intro.advance(), None);
    }

    #[test]
    fn scripted_positions_keep_nearest_pixel_carry_on_both_sides_of_zero() {
        for spawn in [[136, 40], [-136, -40]] {
            let mut intro = EpilogueIntro::new(spawn).unwrap();
            let mut previous = (spawn[0] + APPROACH_OFFSET) as f32;
            while let Some(row) = intro.advance() {
                let x = world_x(row);
                assert!((-0.5..=0.5).contains(&row.carry_x));
                assert_eq!(row.x as f32, x.round_ties_even());
                assert_eq!(row.y, spawn[1]);
                assert!(x <= previous);
                if row.released {
                    assert_eq!(row.x, spawn[0]);
                    assert!((-0.401..-0.399).contains(&row.carry_x));
                }
                previous = x;
            }
        }
    }

    #[test]
    fn rejects_coordinates_that_cannot_express_the_walk() {
        assert!(EpilogueIntro::new([i32::MAX, 0]).is_none());
        assert!(EpilogueIntro::new([i32::MIN, 0]).is_none());
        assert!(EpilogueIntro::new([1 << 23, 0]).is_none());
    }

    #[test]
    fn epilogue_intro_consumes_locked_inputs_and_releases_control_once() {
        use crate::{
            locomotion::NormalLocomotion,
            map::{Map, Node, Value},
            movement::PixelAxis,
            room_run::{DashButtons, DashInput, GripInput, LifecycleEvent, RoomInput, RoomRun},
            vertical::NormalVertical,
        };

        let mut level = Node {
            name: "level",
            attributes: Vec::new(),
            children: Vec::new(),
        };
        level.attributes = vec![
            ("name", Value::Text("lvl_outside".into())),
            ("x", Value::Byte(0)),
            ("y", Value::Byte(0)),
            ("width", Value::Byte(64)),
            ("height", Value::Byte(56)),
        ];
        level.children = vec![
            Node {
                name: "solids",
                attributes: vec![(
                    "innerText",
                    Value::Text(
                        "00000000\n00000000\n00000000\n00000000\n00000000\n11111111".into(),
                    ),
                )],
                children: vec![],
            },
            Node {
                name: "entities",
                attributes: vec![],
                children: vec![Node {
                    name: "player",
                    attributes: vec![("x", Value::Byte(40)), ("y", Value::Byte(40))],
                    children: vec![],
                }],
            },
        ];

        let mut m = Map {
            name: "test",
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: vec![level],
                }],
            },
        };
        let spawn = NormalLocomotion {
            horizontal: PixelAxis::new(40),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(40), 0.0),
        };
        let mut runner = RoomRun::load(&m, "lvl_outside", spawn).unwrap();
        let no_epilogue = runner.enable_epilogue_intro(&m);
        assert!(no_epilogue.is_err());
        m.name = "8-Epilogue";
        runner.enable_ordinary_dash();
        runner.enable_buffered_jump();
        runner.enable_epilogue_intro(&m).unwrap();
        // The opening walk starts outside the room; it must not trigger an
        // ordinary bounds exit or resolve an ordinary dash there.
        assert_eq!(runner.actor.horizontal.position(), 80);
        let held = RoomInput::from_code(b'3').unwrap();
        let dash = |pressed| DashButtons {
            ordinary: DashInput {
                pressed,
                held: true,
            },
            crouch: DashInput::default(),
        };

        for step in 1..=69 {
            let (row, event) = runner
                .step_with_dash_buttons_lifecycle(&m, held, GripInput::default(), dash(step == 1))
                .unwrap();
            assert_eq!(
                event,
                if step == 69 {
                    LifecycleEvent::ControlsReady
                } else {
                    LifecycleEvent::Active
                },
            );
            assert!(!row.motion.jumped && !row.left_bounds);
            assert!(row.side_exit.is_none());
            assert_eq!(runner.actor.horizontal_speed, 0.0);
            assert_eq!(runner.actor.vertical.speed, 0.0);
        }
        assert_eq!(runner.actor.horizontal.position(), 40);
        assert!((-0.401..-0.399).contains(&runner.actor.horizontal.remainder()));

        // Holding jump and dash through release must not mint a new press, but
        // ordinary right acceleration must return.
        let (row, event) = runner
            .step_with_dash_buttons_lifecycle(&m, held, GripInput::default(), dash(false))
            .unwrap();
        assert_eq!(event, LifecycleEvent::Active);
        assert!(!row.motion.jumped);
        assert!(runner.actor.horizontal_speed > 0.0 && runner.actor.horizontal_speed < 90.0);
        assert_eq!(runner.actor.vertical.speed, 0.0);
        let resumed = runner.actor;
        runner.enable_epilogue_intro(&m).unwrap();
        assert_eq!(
            runner.actor, resumed,
            "the same room must not re-arm the intro"
        );
    }
}
