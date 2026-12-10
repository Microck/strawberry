//! Measured outside entrance walk for the base-game Epilogue.
//!
//! The chapter entry may enable this once at its authored outside spawn.
//! It is not a general room-entry effect: reentering outside from the bridge
//! must not replay it. Terrain, camera, animation and chapter flow belong to
//! the caller.

use super::Bounds;
use crate::{
    map::{Node, Value},
    room_collision::{coord, SolidRect},
    terrain::TerrainError,
};

/// First outside cabin cue only. The inside transfer and dialogue are not part
/// of this preview state.
#[derive(Clone, Copy)]
pub(super) struct CabinDoor {
    trigger: SolidRect,
    locked: bool,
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
            locked: false,
        }))
    }

    pub(super) fn overlaps(self, x: i32, feet: i32, height: i32) -> bool {
        !self.locked
            && self.trigger.overlaps(
                x.saturating_sub(4),
                feet.saturating_sub(height),
                x.saturating_add(4),
                feet,
            )
    }

    pub(super) fn locked(self) -> bool {
        self.locked
    }

    pub(super) fn lock(&mut self) {
        self.locked = true;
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
