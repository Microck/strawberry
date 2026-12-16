//! Local Old Site telephone scene timing, independent of the renderer.

use crate::{
    map::{Node, Value},
    room_collision::{coord, SolidRect},
    story::{ScriptedWalk, WalkTarget},
    terrain::TerrainError,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PhoneKind {
    Dream,
    Awake,
}

#[derive(Clone, Copy)]
enum Beat {
    Outbound,
    Wait { until: u16, next: u8 },
    Walk { walk: ScriptedWalk, next: u8 },
    Dialogue,
    Tail { remaining: u16 },
    Done,
}

#[derive(Clone, Copy)]
pub(crate) struct PhoneScene {
    pub kind: PhoneKind,
    trigger: SolidRect,
    pub feet: [i32; 2],
    pub age: u16,
    pub facing_left: bool,
    pub handset: bool,
    pub shadow: bool,
    beat: Beat,
}

impl PhoneScene {
    pub fn from_room(
        room: &Node<'_>,
        offset: [i32; 2],
        kind: PhoneKind,
    ) -> Result<Option<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid Old Site telephone scene geometry");
        let event = match kind {
            PhoneKind::Dream => "end_oldsite_dream",
            PhoneKind::Awake => "end_oldsite_awake",
        };
        let children = |group| {
            room.children
                .iter()
                .filter(move |n| n.name == group)
                .flat_map(|group| &group.children)
        };
        let mut triggers = children("triggers").filter(|n| {
            n.name == "eventTrigger"
                && n.attributes.iter().any(|(key, value)| {
                    *key == "event" && matches!(value, Value::Text(name) if name == event)
                })
        });
        let Some(trigger) = triggers.next() else {
            return Ok(None);
        };
        let mut phones = children("entities").filter(|n| n.name == "payphone");
        let phone = phones.next().ok_or(BAD)?;
        if triggers.next().is_some() || phones.next().is_some() {
            return Err(BAD);
        }
        let world = |entity: &Node<'_>| {
            Some([
                offset[0].checked_add(coord(entity, "x")?)?,
                offset[1].checked_add(coord(entity, "y")?)?,
            ])
        };
        let dimension = |key| coord(trigger, key).filter(|&v| (1..=16_384).contains(&v));
        let [left, top] = world(trigger).ok_or(BAD)?;
        let feet = world(phone)
            .filter(|p| p[0].checked_sub(32).is_some())
            .ok_or(BAD)?;
        Ok(Some(Self {
            kind,
            trigger: SolidRect {
                left,
                top,
                right: left
                    .checked_add(dimension("width").ok_or(BAD)?)
                    .ok_or(BAD)?,
                bottom: top
                    .checked_add(dimension("height").ok_or(BAD)?)
                    .ok_or(BAD)?,
            },
            feet,
            age: 0,
            facing_left: false,
            handset: false,
            shadow: false,
            beat: Beat::Outbound,
        }))
    }

    pub fn observe(&mut self, player: SolidRect) {
        if matches!(self.beat, Beat::Outbound)
            && self
                .trigger
                .overlaps(player.left, player.top, player.right, player.bottom)
        {
            self.beat = Beat::Wait {
                until: if self.kind == PhoneKind::Dream {
                    243
                } else {
                    110
                },
                next: 0,
            };
        }
    }

    pub fn is_active(self) -> bool {
        !matches!(self.beat, Beat::Outbound)
    }

    pub fn dialogue(self) -> bool {
        matches!(self.beat, Beat::Dialogue)
    }

    pub fn ending(self) -> bool {
        matches!(self.beat, Beat::Tail { .. } | Beat::Done)
    }

    pub fn done(self) -> bool {
        matches!(self.beat, Beat::Done)
    }

    pub fn next_walk(&mut self, x: i32) -> Option<ScriptedWalk> {
        self.age = self.age.saturating_add(1);
        match self.beat {
            Beat::Wait { until, next } if self.age >= until => match (self.kind, next) {
                (PhoneKind::Dream, 0) => self.walk(x, self.feet[0] - 24, 1),
                (PhoneKind::Dream, 1) => {
                    self.facing_left = true;
                    self.wait(90, 2);
                }
                (PhoneKind::Dream, 2) => {
                    self.facing_left = false;
                    self.wait(15, 3);
                }
                (_, 0 | 3) => self.walk(x, self.feet[0] - 4, 4),
                (_, 4) => {
                    self.handset = true;
                    self.wait(
                        if self.kind == PhoneKind::Dream {
                            61
                        } else {
                            376
                        },
                        5,
                    );
                }
                (_, 5) => self.beat = Beat::Dialogue,
                _ => (),
            },
            Beat::Tail { remaining: 1 } => self.beat = Beat::Done,
            Beat::Tail { remaining } => {
                self.beat = Beat::Tail {
                    remaining: remaining - 1,
                };
            }
            _ => (),
        }
        match self.beat {
            Beat::Walk { walk, .. } => Some(walk),
            _ => None,
        }
    }

    fn walk(&mut self, x: i32, to: i32, next: u8) {
        self.facing_left = x > to;
        self.beat = Beat::Walk {
            walk: ScriptedWalk::new(WalkTarget::Near(to), x),
            next,
        };
    }

    fn wait(&mut self, duration: u16, next: u8) {
        self.beat = Beat::Wait {
            until: self.age.saturating_add(duration),
            next,
        };
    }

    pub fn walked(&mut self) {
        if let Beat::Walk { next, .. } = self.beat {
            self.wait(
                match (self.kind, next) {
                    (PhoneKind::Dream, 1) => 91,
                    (PhoneKind::Dream, _) => 118,
                    (PhoneKind::Awake, _) => 75,
                },
                next,
            );
        }
    }

    pub fn reveal_shadow(&mut self) -> Option<u16> {
        if !self.dialogue() || self.kind != PhoneKind::Dream || self.shadow {
            return None;
        }
        self.shadow = true;
        Some(60)
    }

    pub fn confirm_dialogue(&mut self) -> bool {
        if !self.dialogue() || (self.kind == PhoneKind::Dream && !self.shadow) {
            return false;
        }
        // The player can leave a dialogue open indefinitely. Its scene age
        // may already be saturated, but the acknowledged tail still runs in full.
        self.beat = Beat::Tail {
            remaining: if self.kind == PhoneKind::Dream {
                180
            } else {
                30
            },
        };
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(kind: PhoneKind) -> PhoneScene {
        PhoneScene {
            kind,
            trigger: SolidRect {
                left: 80,
                top: 0,
                right: 112,
                bottom: 30,
            },
            feet: [160, 30],
            age: 0,
            facing_left: false,
            handset: false,
            shadow: false,
            beat: Beat::Outbound,
        }
    }

    #[test]
    fn dream_handoff_waits_its_full_tail_after_a_long_dialogue_idle() {
        phone_handoff_waits_its_full_tail(PhoneKind::Dream);
    }

    #[test]
    fn awake_handoff_waits_its_full_tail_after_a_long_dialogue_idle() {
        phone_handoff_waits_its_full_tail(PhoneKind::Awake);
    }

    fn phone_handoff_waits_its_full_tail(kind: PhoneKind) {
        use crate::{
            locomotion::NormalLocomotion,
            map::Map,
            movement::PixelAxis,
            room_run::{GripInput, LifecycleEvent, RoomInput, RoomRun},
            vertical::NormalVertical,
        };

        let node = |name, attributes, children| Node {
            name,
            attributes,
            children,
        };
        let fixture = |name, event| {
            let room = |name, origin, mut children: Vec<Node<'static>>| {
                children.push(node(
                    "solids",
                    vec![(
                        "innerText",
                        Value::Text("\n\n\n\n\n\n\n\n1111111111111111".into()),
                    )],
                    vec![],
                ));
                node(
                    "level",
                    vec![
                        ("name", Value::Text(name)),
                        ("x", Value::Int(origin)),
                        ("y", Value::Int(0)),
                        ("width", Value::Byte(128)),
                        ("height", Value::Byte(96)),
                    ],
                    children,
                )
            };
            let spawn = || {
                node(
                    "player",
                    vec![("x", Value::Byte(16)), ("y", Value::Byte(64))],
                    vec![],
                )
            };
            let story_room = room(
                name,
                0,
                vec![
                    node(
                        "entities",
                        vec![],
                        vec![
                            spawn(),
                            node(
                                "payphone",
                                vec![("x", Value::Byte(96)), ("y", Value::Byte(64))],
                                vec![],
                            ),
                        ],
                    ),
                    node(
                        "triggers",
                        vec![],
                        vec![node(
                            "eventTrigger",
                            vec![
                                ("event", Value::Text(event)),
                                ("x", Value::Byte(32)),
                                ("y", Value::Byte(48)),
                                ("width", Value::Byte(16)),
                                ("height", Value::Byte(16)),
                            ],
                            vec![],
                        )],
                    ),
                ],
            );
            Map {
                name: "2-OldSite",
                root: node(
                    "Map",
                    vec![],
                    vec![node(
                        "levels",
                        vec![],
                        vec![
                            story_room,
                            room(
                                "lvl_end_0".into(),
                                256,
                                vec![node("entities", vec![], vec![spawn()])],
                            ),
                        ],
                    )],
                ),
            }
        };

        let (name, event, duration, cue_wait) = match kind {
            PhoneKind::Dream => ("lvl_13", "end_oldsite_dream", 180, 60),
            PhoneKind::Awake => ("lvl_end_6", "end_oldsite_awake", 30, 0),
        };
        let map = fixture(name.into(), event.into());
        let start = || {
            let mut room = RoomRun::load(
                &map,
                name,
                NormalLocomotion {
                    horizontal: PixelAxis::new(16),
                    horizontal_speed: 0.0,
                    vertical: NormalVertical::new(PixelAxis::new(64), 0.0),
                },
            )
            .unwrap();
            room.enable_old_site_story(&map).unwrap();
            room
        };
        let step = |room: &mut RoomRun, code| {
            let (row, lifecycle) = room
                .step_with_lifecycle(
                    &map,
                    RoomInput::from_code(code).unwrap(),
                    GripInput::default(),
                )
                .unwrap();
            assert_eq!(lifecycle, LifecycleEvent::Active);
            assert!(!row.left_bounds && row.side_exit.is_none());
        };

        for confirmation_age in [None, Some(65_534), Some(65_535), Some(66_000)] {
            let mut room = start();
            assert!(!room.finish_old_site_phone());
            for _ in 0..30 {
                step(&mut room, b'2');
                if room.old_site_phone_state() == Some((kind, true, false)) {
                    break;
                }
            }
            assert_eq!(room.old_site_phone_state(), Some((kind, true, false)));
            let mut approach_ticks = 0;
            for _ in 0..1_000 {
                approach_ticks += 1;
                step(&mut room, b'0');
                if room.old_site_phone_dialogue(kind) {
                    break;
                }
            }
            assert!(room.old_site_phone_dialogue(kind));
            let idle_ticks = confirmation_age.map_or(0, |age| age - approach_ticks - cue_wait);
            for _ in 0..idle_ticks {
                step(&mut room, b'0');
            }
            assert!(room.old_site_phone_dialogue(kind));
            if kind == PhoneKind::Dream {
                assert!(room.old_site_awake_room(&map).is_err());
                assert!(!room.finish_old_site_phone());
                assert_eq!(room.old_site_phone_cue(0), Some(60));
                assert_eq!(room.old_site_phone_cue(0), None);
                for _ in 0..cue_wait {
                    step(&mut room, b'0');
                }
            }
            assert!(room.finish_old_site_phone());
            assert!(!room.finish_old_site_phone());
            assert!(room.old_site_phone_ending());
            let mut fresh = start();
            assert_eq!(fresh.old_site_phone_state(), Some((kind, false, false)));
            assert!(!fresh.finish_old_site_phone());
            for elapsed in 1..=duration {
                step(&mut room, b'0');
                assert_eq!(
                    room.old_site_phone_state(),
                    Some((kind, true, elapsed == duration)),
                    "{kind:?} confirmed at age {confirmation_age:?}, ending update {elapsed}",
                );
                if kind == PhoneKind::Dream && elapsed < duration {
                    assert!(room.old_site_awake_room(&map).is_err());
                }
            }
            if kind == PhoneKind::Dream {
                assert_eq!(room.old_site_awake_room(&map).unwrap().name, "lvl_end_0");
            }
        }
    }

    #[test]
    fn only_dream_scene_waits_for_the_shadow_cue() {
        for kind in [PhoneKind::Dream, PhoneKind::Awake] {
            let mut s = scene(kind);
            s.observe(SolidRect {
                left: 72,
                top: 10,
                right: 80,
                bottom: 30,
            });
            assert!(!s.is_active());
            s.observe(SolidRect {
                left: 73,
                top: 10,
                right: 81,
                bottom: 30,
            });
            assert!(s.is_active());
            assert!(!s.confirm_dialogue());
            let mut walks = 0;
            for _ in 0..800 {
                if s.next_walk(140).is_some() {
                    walks += 1;
                    s.walked();
                }
            }
            assert!(s.dialogue() && s.handset);
            assert_eq!(walks, if kind == PhoneKind::Dream { 2 } else { 1 });
            if kind == PhoneKind::Dream {
                assert!(!s.confirm_dialogue());
                assert_eq!(s.reveal_shadow(), Some(60));
            }
            assert_eq!(s.reveal_shadow(), None);
            assert!(s.confirm_dialogue());
            assert!(!s.done());
            for _ in 0..180 {
                s.next_walk(140);
            }
            assert!(s.done());
        }
    }
}
