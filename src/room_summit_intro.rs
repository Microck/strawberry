//! Summit A-side chapter-start phase clock.
//!
//! Tick 1 is the first comparable update of the local chapter-start replays
//! (TAS export frame 2). The caller advances it once per simulation update.
//! This controller does not compute scripted movement, visual jitter, camera
//! effects, terrain, or room transitions. The handoff is an event for the
//! caller, not an ordinary bounds exit.

use crate::{map::Map, room_run::RoomRun, terrain::TerrainError};

pub const SUMMIT_INTRO_ROOM: &str = "lvl_a-00-intro";
pub const SUMMIT_CHECKPOINT_ROOM: &str = "lvl_a-00";

/// Authored world-space entry and settled checkpoint. The two coordinates
/// are not the handoff position or trajectory; they are the start and end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SummitIntroRooms {
    pub intro_spawn: [i32; 2],
    pub checkpoint_spawn: [i32; 2],
}

impl SummitIntroRooms {
    /// Validate both endpoints before starting a scripted intro. Never treat
    /// a missing or ambiguous room as permission to fall back to another.
    pub fn resolve(map: &Map<'_>) -> Result<Self, TerrainError> {
        if map.name != "7-Summit" {
            return Err(TerrainError("expected the Summit A-side map"));
        }
        Ok(Self {
            intro_spawn: RoomRun::single_spawn(map, SUMMIT_INTRO_ROOM)?,
            checkpoint_spawn: RoomRun::spawn_at(map, SUMMIT_CHECKPOINT_ROOM, 0)?,
        })
    }
}

const LAUNCH: u16 = 246;
const HANDOFF: u16 = 247;
const LAND: u16 = 301;
const UNLOCK: u16 = 324;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SummitIntroPhase {
    LockedIntro,
    Launch,
    DestinationJump,
    LandedDelay,
    Normal,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SummitIntroEvent {
    Launch,
    Handoff,
    Land,
    Unlock,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SummitIntroStep {
    /// Phase at the end of this update.
    pub phase: SummitIntroPhase,
    /// Emitted on the boundary update only.
    pub event: Option<SummitIntroEvent>,
    /// Whether this update should process live input.
    pub accepts_input: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SummitIntro {
    age: u16,
}

impl SummitIntro {
    pub const fn new() -> Self {
        Self { age: 0 }
    }

    pub fn advance(&mut self) -> SummitIntroStep {
        use SummitIntroEvent as Event;
        use SummitIntroPhase as Phase;

        // Once unlocked, keep returning the normal state without advancing a
        // counter or replaying the unlock event.
        if self.age == UNLOCK {
            return SummitIntroStep {
                phase: Phase::Normal,
                event: None,
                accepts_input: true,
            };
        }

        self.age += 1;
        let (phase, event) = match self.age {
            LAUNCH => (Phase::Launch, Some(Event::Launch)),
            HANDOFF => (Phase::DestinationJump, Some(Event::Handoff)),
            LAND => (Phase::LandedDelay, Some(Event::Land)),
            UNLOCK => (Phase::Normal, Some(Event::Unlock)),
            age if age < LAUNCH => (Phase::LockedIntro, None),
            age if age < LAND => (Phase::DestinationJump, None),
            _ => (Phase::LandedDelay, None),
        };
        SummitIntroStep {
            phase,
            event,
            // The measured unlock update ends stationary. Do not retain or
            // replay input sampled while locked. The first update with live
            // input is separate from changing the end-of-update phase.
            accepts_input: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        SummitIntro, SummitIntroEvent as Event, SummitIntroPhase as Phase, SummitIntroRooms,
        SUMMIT_CHECKPOINT_ROOM, SUMMIT_INTRO_ROOM,
    };
    use crate::map::{Map, Node, Value};

    fn room(name: &'static str, left: i16, top: i16, xs: &[u8]) -> Node<'static> {
        Node {
            name: "level",
            attributes: vec![
                ("name", Value::Text(name.into())),
                ("x", Value::Short(left)),
                ("y", Value::Short(top)),
                ("width", Value::Byte(64)),
                ("height", Value::Byte(64)),
            ],
            children: vec![Node {
                name: "entities",
                attributes: vec![],
                children: xs
                    .iter()
                    .map(|&x| Node {
                        name: "player",
                        attributes: vec![("x", Value::Byte(x)), ("y", Value::Byte(40))],
                        children: vec![],
                    })
                    .collect(),
            }],
        }
    }

    fn map(rooms: Vec<Node<'static>>) -> Map<'static> {
        Map {
            name: "7-Summit",
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: rooms,
                }],
            },
        }
    }

    #[test]
    fn exact_named_endpoints_use_the_expected_spawn_rules() {
        let m = map(vec![
            room("decoy", 0, 0, &[24]),
            room(SUMMIT_CHECKPOINT_ROOM, 112, -46, &[36, 12]),
            room(SUMMIT_INTRO_ROOM, -16, 8, &[20]),
        ]);
        assert_eq!(
            SummitIntroRooms::resolve(&m).unwrap(),
            SummitIntroRooms {
                intro_spawn: [4, 48],
                checkpoint_spawn: [148, -6],
            }
        );
    }

    #[test]
    fn rejects_wrong_map_and_missing_ambiguous_or_unindexed_endpoints() {
        let intro = || room(SUMMIT_INTRO_ROOM, 0, 0, &[20]);
        let checkpoint = || room(SUMMIT_CHECKPOINT_ROOM, -8, 24, &[20, 32]);
        let mut wrong = map(vec![intro(), checkpoint()]);
        wrong.name = "9-Core";
        assert_eq!(
            SummitIntroRooms::resolve(&wrong),
            Err(crate::terrain::TerrainError(
                "expected the Summit A-side map"
            ))
        );
        for rooms in [
            vec![checkpoint()],
            vec![intro()],
            vec![intro(), intro(), checkpoint()],
            vec![intro(), checkpoint(), checkpoint()],
            vec![room(SUMMIT_INTRO_ROOM, 0, 0, &[16, 24]), checkpoint()],
            vec![intro(), room(SUMMIT_CHECKPOINT_ROOM, 0, 0, &[])],
        ] {
            assert!(SummitIntroRooms::resolve(&map(rooms)).is_err());
        }
    }

    #[test]
    fn follows_the_measured_chapter_start_boundaries() {
        let mut scene = SummitIntro::new();
        let mut events = Vec::new();
        for update in 1..=360 {
            let step = scene.advance();
            let phase = match update {
                1..=245 => Phase::LockedIntro,
                246 => Phase::Launch,
                247..=300 => Phase::DestinationJump,
                301..=323 => Phase::LandedDelay,
                _ => Phase::Normal,
            };
            assert_eq!(step.phase, phase, "chapter update {update}");
            assert_eq!(step.accepts_input, update >= 325);
            if let Some(event) = step.event {
                events.push((update, event));
            }
        }
        assert_eq!(
            events,
            [
                (246, Event::Launch),
                (247, Event::Handoff),
                (301, Event::Land),
                (324, Event::Unlock),
            ]
        );
    }

    #[test]
    fn an_unlocked_or_restarted_intro_cannot_duplicate_events() {
        let mut scene = SummitIntro::new();
        for _ in 0..324 {
            scene.advance();
        }
        for _ in 0..=u16::MAX {
            let step = scene.advance();
            assert!(step.accepts_input);
            assert_eq!(step.phase, Phase::Normal);
            assert!(step.event.is_none());
        }

        assert_eq!(SummitIntro::new(), SummitIntro::default());
        let start = SummitIntro::new().advance();
        assert_eq!(start.phase, Phase::LockedIntro);
        assert!(start.event.is_none());
        assert!(!start.accepts_input);
    }

    #[test]
    fn held_right_is_suppressed_until_the_first_normal_input_update() {
        // Exported frames 314–343 held Right. Use a synthetic integer
        // counter to test input eligibility without pretending to model
        // the actor's original fractional movement.
        let mut scene = SummitIntro::new();
        let mut accepted = Vec::new();
        for update in 1..=360 {
            let step = scene.advance();
            let source_frame = update + 1;
            if (314..=343).contains(&source_frame) && step.accepts_input {
                accepted.push(source_frame);
            }
            if source_frame == 325 {
                assert_eq!(step.event, Some(Event::Unlock));
                assert_eq!(step.phase, Phase::Normal);
                assert!(!step.accepts_input);
            }
        }
        assert_eq!(accepted, (326..=343).collect::<Vec<_>>());
    }
}
