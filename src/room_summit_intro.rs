//! Summit A-side chapter-start phase clock.
//!
//! Tick 1 is the first comparable update of the local chapter-start replays
//! (TAS export frame 2). The caller advances it once per simulation update.
//! The phase clock is presentation-independent. The geometry-only adapter
//! uses a separate scripted flight and real collision to mount the checkpoint;
//! it does not recreate visual jitter, camera effects, sprites or audio.

use crate::{
    locomotion::{CollisionProbe, NormalLocomotion},
    map::Map,
    movement::PixelAxis,
    room_run::{RoomRun, REFERENCE_DT},
    terrain::TerrainError,
    vertical::NormalVertical,
};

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

/// Geometry-only chapter start. Scripted phases never run ordinary locomotion;
/// after the end-of-update unlock, SDL resumes its normal input path.
pub struct SummitIntroPreview {
    rooms: SummitIntroRooms,
    clock: SummitIntro,
    flight: Option<SummitFlight>,
}

impl SummitIntroPreview {
    pub fn new(rooms: SummitIntroRooms) -> Self {
        Self {
            rooms,
            clock: SummitIntro::new(),
            flight: None,
        }
    }

    pub fn advance(
        &mut self,
        map: &Map<'_>,
        room: &mut RoomRun,
    ) -> Result<SummitIntroStep, TerrainError> {
        const INVALID: TerrainError = TerrainError("unsupported Summit intro geometry or phase");
        let step = self.clock.advance();
        use SummitIntroEvent as Event;
        use SummitIntroPhase as Phase;
        if step.accepts_input {
            return Ok(step);
        }
        let checkpoint = self.rooms.checkpoint_spawn;
        match step.phase {
            Phase::LockedIntro => {
                if room.name != SUMMIT_INTRO_ROOM {
                    return Err(INVALID);
                }
                // The deterministic center of the measured envelope, without
                // original shake RNG, visual movement, or camera effects.
                let age = self.clock.age - 1;
                let rise = if age < 155 {
                    0.0
                } else if age < 215 {
                    let t = f64::from(age - 155) / 60.0;
                    let ease = if t < 0.5 {
                        4.0 * t.powi(3)
                    } else {
                        1.0 - 4.0 * (1.0 - t).powi(3)
                    };
                    60.0 * ease
                } else {
                    let t = f64::from(age - 215) / 60.0;
                    let turn = 60.0 * (1.0 - 4.0 * (1.0_f64 / 60.0).powi(3));
                    turn - 160.0 * (1.0 - (std::f64::consts::PI * t).cos())
                };
                let y = f64::from(self.rooms.intro_spawn[1]) + rise;
                let whole = y.round();
                if !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&whole) {
                    return Err(INVALID);
                }
                let y =
                    PixelAxis::from_snapshot(whole as i32, (y - whole) as f32).ok_or(INVALID)?;
                room.actor.vertical = NormalVertical::new(y, 0.0);
            }
            Phase::Launch => {
                let flight = SummitFlight::launch(checkpoint).ok_or(INVALID)?;
                room.actor = flight.actor();
                self.flight = Some(flight);
            }
            Phase::DestinationJump | Phase::LandedDelay
                if step.event == Some(Event::Land) || step.phase == Phase::DestinationJump =>
            {
                let flight = self.flight.as_mut().ok_or(INVALID)?;
                let stage = flight.advance(room).ok_or(INVALID)?;
                if step.event == Some(Event::Handoff) {
                    if room.name != SUMMIT_INTRO_ROOM || flight.age != 1 {
                        return Err(INVALID);
                    }
                    let mut destination =
                        RoomRun::load(map, SUMMIT_CHECKPOINT_ROOM, flight.actor())?;
                    destination.enable_buffered_jump();
                    destination.enable_ordinary_dash();
                    destination.enable_spike_respawn(map)?;
                    destination.enable_floor_springs(map)?;
                    destination.enable_zip_movers(map)?;
                    destination.enable_crumble_blocks(map)?;
                    destination.enable_falling_blocks(map)?;
                    destination.enable_dash_blocks(map)?;
                    destination.enable_dash_refills(map)?;
                    *room = destination;
                } else if room.name != SUMMIT_CHECKPOINT_ROOM {
                    return Err(INVALID);
                }
                room.actor = flight.actor();
                if (stage == Stage::Landed) != (step.event == Some(Event::Land))
                    || (stage == Stage::Landed
                        && (flight.x != checkpoint[0]
                            || flight.flight.y != PixelAxis::new(checkpoint[1])))
                {
                    return Err(INVALID);
                }
            }
            Phase::LandedDelay | Phase::Normal => {}
            Phase::DestinationJump => return Err(INVALID),
        }
        Ok(step)
    }
}

const GRAVITY: f32 = 800.0;

#[derive(Clone, Copy, Debug)]
struct Flight {
    y: PixelAxis,
    vy: f32,
}

impl Flight {
    fn seeded(floor: i32, offset: i32, vy: f32) -> Option<Self> {
        Some(Self {
            y: PixelAxis::new(floor.checked_add(offset)?),
            vy,
        })
    }

    fn advance(&mut self, chamber: &RoomRun) -> Option<bool> {
        self.vy += GRAVITY * REFERENCE_DT;
        let probe = if self.vy < 0.0 {
            CollisionProbe::Up
        } else {
            CollisionProbe::Down
        };
        let local_x = chamber
            .actor
            .horizontal
            .position()
            .checked_sub(chamber.bounds.left)?;
        let top = chamber.bounds.top;
        let attempt = self.y.advance_until_blocked(self.vy * REFERENCE_DT, |y| {
            y.checked_sub(top)
                .is_none_or(|local_y| chamber.collision.blocks_standing(probe, local_x, local_y))
        })?;
        if attempt.blocked {
            self.vy = 0.0;
        }
        Some(attempt.blocked)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stage {
    Launch,
    Destination,
    Ballistic,
    ApexHold,
    Landed,
}

#[derive(Clone, Copy, Debug)]
struct SummitFlight {
    checkpoint: [i32; 2],
    x: i32,
    age: u16,
    stage: Stage,
    flight: Flight,
    held: Option<u16>,
}

impl SummitFlight {
    // Measured canonical branch only, relative to the authored destination.
    // Nearby observed source jitter was snapped away before this event.
    fn launch(checkpoint: [i32; 2]) -> Option<Self> {
        Some(Self {
            checkpoint,
            x: checkpoint[0].checked_sub(1)?,
            age: 0,
            stage: Stage::Launch,
            flight: Flight::seeded(checkpoint[1], 12, -105.0)?,
            held: None,
        })
    }

    fn actor(self) -> NormalLocomotion {
        NormalLocomotion {
            horizontal: PixelAxis::new(self.x),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(self.flight.y, self.flight.vy),
        }
    }

    fn advance(&mut self, chamber: &RoomRun) -> Option<Stage> {
        if self.stage == Stage::Landed {
            return Some(Stage::Landed);
        }
        self.age = self.age.checked_add(1)?;
        match self.age {
            1..=5 => {
                self.stage = Stage::Destination;
                self.flight = Flight::seeded(self.checkpoint[1], 12 - i32::from(self.age), -105.0)?;
            }
            6..=12 => {
                self.x = self.checkpoint[0];
                // Calibrated shove displacements, distinct from reported speed.
                // The callback's own substeps are not observed by this model.
                let extra = if self.age <= 7 { 2.666_668 } else { 2.0 };
                self.flight
                    .y
                    .advance_until_blocked(self.flight.vy * REFERENCE_DT - extra, |_| false)?;
            }
            _ => {
                if self.age == 13 {
                    self.flight.vy = -100.0;
                }
                if let Some(left) = self.held.filter(|left| *left > 0) {
                    self.stage = Stage::ApexHold;
                    self.flight.vy = 0.0;
                    self.held = Some(left - 1);
                } else {
                    self.stage = Stage::Ballistic;
                    let descending = self.flight.vy >= 0.0;
                    let blocked = self.flight.advance(chamber)?;
                    if blocked && descending {
                        self.stage = Stage::Landed;
                    } else if blocked {
                        return None; // No ceiling-contact branch established.
                    } else if self.held.is_none() && self.flight.vy > 0.0 {
                        self.held = Some(20);
                    }
                }
            }
        }
        Some(self.stage)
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

    #[test]
    fn geometry_preview_requires_a_real_floor_at_the_indexed_spawn() {
        use super::{RoomRun, SummitIntroPreview};
        use crate::{locomotion::NormalLocomotion, movement::PixelAxis, vertical::NormalVertical};

        for floor in [true, false] {
            let from = room(SUMMIT_INTRO_ROOM, -16, 8, &[20]);
            let mut to = room(SUMMIT_CHECKPOINT_ROOM, 112, 0, &[36, 12]);
            let mut tiles = ["00000000"; 8];
            if floor {
                tiles[5] = "11111111";
            }
            to.children.push(Node {
                name: "solids",
                attributes: vec![("innerText", Value::Text(tiles.join("\n").into()))],
                children: vec![],
            });
            let m = map(vec![from, to]);
            let resolved = SummitIntroRooms::resolve(&m).unwrap();
            let [x, y] = resolved.intro_spawn;
            let mut room = RoomRun::load(
                &m,
                SUMMIT_INTRO_ROOM,
                NormalLocomotion {
                    horizontal: PixelAxis::new(x),
                    horizontal_speed: 0.0,
                    vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
                },
            )
            .unwrap();
            let mut preview = SummitIntroPreview::new(resolved);
            for age in 1..=300 {
                let step = preview.advance(&m, &mut room).unwrap();
                assert!(!step.accepts_input);
                assert_eq!(
                    room.name,
                    if age <= 246 {
                        SUMMIT_INTRO_ROOM
                    } else {
                        SUMMIT_CHECKPOINT_ROOM
                    }
                );
            }
            let landing = preview.advance(&m, &mut room);
            if floor {
                assert_eq!(landing.unwrap().event, Some(Event::Land));
                assert_eq!(
                    room.actor.vertical.axis,
                    PixelAxis::new(resolved.checkpoint_spawn[1])
                );
                assert_eq!(room.actor.vertical.speed, 0.0);
                for _ in 302..=324 {
                    assert!(!preview.advance(&m, &mut room).unwrap().accepts_input);
                }
                assert!(preview.advance(&m, &mut room).unwrap().accepts_input);
            } else {
                assert!(landing.is_err());
            }
        }
    }
}
