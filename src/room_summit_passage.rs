//! Inventory and stationary hazards for the two standalone Summit A openings.
//! Ordinary dash entry, aim, buffering, cooldown, collisions and retries still
//! run on the same room actor. Neither input edges nor time grant extra uses.

use super::{
    coord, room_bounds, room_temple_crystal::TempleCrystal, DashButtons, GripInput, LifecycleEvent,
    Map, Node, RoomInput, RoomRun, RoomTick, SideExit, TerrainError, Value, REFERENCE_DT,
};
use crate::{room_summit_intro::SUMMIT_CHECKPOINT_ROOM, spring::SpringSet};

const EAST: &str = "lvl_a-01";
const ONWARD: &str = "lvl_a-02";
const RECEIVER: &str = "lvl_a-03";
const FIFTH: &str = "lvl_a-04";
const SIXTH: &str = "lvl_a-05";
const SEVENTH: &str = "lvl_a-06";
const BAD: TerrainError = TerrainError("unsupported Summit checkpoint passage");

pub struct SummitPassage {
    reserve: bool,
    onward: bool,
}

impl SummitPassage {
    /// Only the indexed arrival and the intro's stationary handoff start here.
    pub fn begin(map: &Map<'_>, room: &mut RoomRun) -> Result<Self, TerrainError> {
        Self::begin_inner(map, room, false)
    }

    /// Opt in to the verified onward seams from the same starting state.
    pub fn begin_onward(map: &Map<'_>, room: &mut RoomRun) -> Result<Self, TerrainError> {
        Self::begin_inner(map, room, true)
    }

    fn begin_inner(map: &Map<'_>, room: &mut RoomRun, onward: bool) -> Result<Self, TerrainError> {
        if room.name != SUMMIT_CHECKPOINT_ROOM {
            return Err(BAD);
        }
        let spawn = RoomRun::spawn_at(map, SUMMIT_CHECKPOINT_ROOM, 0)?;
        if [
            room.actor.horizontal.position(),
            room.actor.vertical.axis.position(),
        ] != spawn
            || room.actor.horizontal_speed != 0.0
            || room.actor.vertical.speed != 0.0
            || !room
                .ordinary_dash
                .is_some_and(|d| d.charged && d.active.is_none())
        {
            return Err(BAD);
        }
        Self::mount(map, room, onward)?;
        // Intro handoff and direct entry must share the same lateral clock.
        room.enable_timed_side_handoffs();
        Ok(Self {
            reserve: true,
            onward,
        })
    }

    fn admits(room: &str, onward: bool) -> bool {
        matches!(room, SUMMIT_CHECKPOINT_ROOM | EAST)
            || (onward && matches!(room, ONWARD | RECEIVER | FIFTH | SIXTH | SEVENTH))
    }

    fn mount(map: &Map<'_>, room: &mut RoomRun, onward: bool) -> Result<(), TerrainError> {
        if map.name != "7-Summit"
            || !Self::admits(&room.name, onward)
            || room.spike_checkpoint.is_none()
        {
            return Err(BAD);
        }
        let level = RoomRun::find_room(map, &room.name)?;
        if room_bounds(level)? != room.bounds {
            return Err(BAD);
        }
        let mut crystals = Vec::new();
        for entity in level
            .children
            .iter()
            .filter(|group| group.name == "entities")
            .flat_map(|group| &group.children)
            .filter(|e| e.name == "spinner")
        {
            if crystals.len() == 1024 {
                return Err(BAD);
            }
            let center = stationary_center(entity)?;
            // The receiving chamber includes perimeter crystals centered
            // just beyond a tile edge. Keep their complete collision shapes.
            let bounds = room.bounds;
            let x = bounds.left.checked_add(center[0]).ok_or(BAD)?;
            let y = bounds.top.checked_add(center[1]).ok_or(BAD)?;
            let perimeter = matches!(
                room.name.as_str(),
                EAST | ONWARD | RECEIVER | FIFTH | SIXTH | SEVENTH
            ) && (bounds.left.saturating_sub(8)..=bounds.right.saturating_add(8))
                .contains(&x)
                && (bounds.top.saturating_sub(8)..=bounds.bottom.saturating_add(8)).contains(&y);
            if !(bounds.contains(x, y) || perimeter) {
                return Err(BAD);
            }
            crystals.push(TempleCrystal::Stationary(center));
        }
        // Replace the preview's partial roster atomically. The first measured
        // crystal is already in the map and must not be drawn or sampled twice.
        let springs = match (onward, room.name.as_str()) {
            (true, ONWARD) => Some(SpringSet::from_room(level, false)?),
            // Mount only the verified opposing springs in this visit.
            (true, RECEIVER) => SpringSet::directional_owners(
                level,
                &[
                    (12, -1, [1352, -728]),
                    (17, 1, [1384, -720]),
                    (15, -1, [1624, -728]),
                    (18, 1, [1656, -704]),
                ],
            )?,
            // This launch is required by the verified upward/east route.
            (true, FIFTH) => SpringSet::directional_owners(level, &[(26, 1, [2072, -816])])?,
            (true, SIXTH) => SpringSet::directional_owners(level, &[(58, 1, [2688, -1000])])?,
            _ => None,
        };
        room.temple_crystals = crystals;
        if let Some(springs) = springs {
            room.floor_springs = Some(springs);
        }
        Ok(())
    }

    /// Follow only the verified east seams. A missing or unexpected neighbor
    /// must never become an indexed spawn or an unguarded generic room.
    pub fn follow(
        &self,
        room: &RoomRun,
        map: &Map<'_>,
        side: SideExit,
    ) -> Result<Option<RoomRun>, TerrainError> {
        if map.name != "7-Summit" || side != SideExit::Right {
            return Ok(None);
        }
        let target = match room.name.as_str() {
            SUMMIT_CHECKPOINT_ROOM => EAST,
            EAST if self.onward => ONWARD,
            ONWARD if self.onward => RECEIVER,
            RECEIVER if self.onward => FIFTH,
            FIFTH if self.onward => SIXTH,
            SIXTH if self.onward => SEVENTH,
            _ => return Ok(None),
        };
        let mut next = room.enter_side_room(map, side)?;
        if next.name != target
            || next.horizontal_handoff.is_none()
            || (matches!(target, RECEIVER | FIFTH | SIXTH | SEVENTH) && next.actor != room.actor)
        {
            return Err(BAD);
        }
        next.enable_spike_respawn(map)?;
        Self::mount(map, &mut next, self.onward)?;
        Ok(Some(next))
    }

    pub fn step(
        &mut self,
        room: &mut RoomRun,
        map: &Map<'_>,
        input: RoomInput,
        grip: GripInput,
        buttons: DashButtons,
    ) -> Result<(RoomTick, LifecycleEvent), TerrainError> {
        if map.name != "7-Summit" || !Self::admits(&room.name, self.onward) {
            return Err(BAD);
        }
        let crossing = room.horizontal_handoff.is_some();
        let before = room.ordinary_dash.ok_or(BAD)?;
        if let Some(springs) = room.floor_springs.as_mut() {
            springs.wall_launched = false;
        }
        let (row, phase) = room.step_with_dash_buttons_lifecycle(map, input, grip, buttons)?;
        if phase == LifecycleEvent::Spawned {
            // The runner rebuilt this room at its own current retry point.
            Self::mount(map, room, self.onward)?;
            self.reserve = true;
        } else if crossing {
            // The stock handoff restores the ordinary charge on release.
            if room.horizontal_handoff.is_none() {
                self.reserve = true;
            }
        } else if phase == LifecycleEvent::Active {
            let dash = room.ordinary_dash.as_mut().ok_or(BAD)?;
            // Replenish the reserve on the runner's own empty-to-ready
            // transition, including a collected refill in the receiving
            // room. No pickup is inferred from location or button timing.
            let wall_launched = room
                .floor_springs
                .as_mut()
                .is_some_and(|springs| std::mem::take(&mut springs.wall_launched));
            if wall_launched || (!before.charged && dash.charged) {
                self.reserve = true;
            }
            if before.active.is_some() {
                return Ok((row, phase));
            }
            // The idle controller's regular ground refill happens before it
            // checks the buffered button on this same update.
            if row.motion.before_move_grounded && before.refill_delay <= REFERENCE_DT {
                self.reserve = true;
            }
            if dash.active.is_some() && self.reserve {
                // Only an accepted new burst can consume the reserve. The
                // ordinary controller already spent its charge on this dash.
                dash.charged = true;
                self.reserve = false;
            }
        }
        Ok((row, phase))
    }
}

fn stationary_center(entity: &Node<'_>) -> Result<[i32; 2], TerrainError> {
    if !entity.children.is_empty()
        || entity
            .attributes
            .iter()
            .any(|(key, value)| *key == "attachToSolid" && !matches!(value, Value::Bool(false)))
    {
        return Err(BAD);
    }
    Ok([
        coord(entity, "x").ok_or(BAD)?,
        coord(entity, "y").ok_or(BAD)?,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        climb::ClimbMotion,
        locomotion::NormalLocomotion,
        movement::{Direction, PixelAxis},
        room_run::DashInput,
        vertical::NormalVertical,
    };

    fn entity(name: &'static str, x: i32, y: i32) -> Node<'static> {
        Node {
            name,
            attributes: vec![("x", Value::Int(x)), ("y", Value::Int(y))],
            children: vec![],
        }
    }

    fn fixture(mut extra: Vec<Node<'static>>) -> Map<'static> {
        let mut level = entity("level", -64, -32);
        level.attributes.extend([
            ("name", Value::Text(SUMMIT_CHECKPOINT_ROOM.into())),
            ("width", Value::Int(512)),
            ("height", Value::Int(256)),
        ]);
        let mut rows = vec!["0".repeat(64); 29];
        rows.extend(vec!["1".repeat(64); 3]);
        extra.push(entity("player", 64, 232));
        level.children = vec![
            Node {
                name: "solids",
                attributes: vec![("innerText", Value::Text(rows.join("\n").into()))],
                children: vec![],
            },
            Node {
                name: "entities",
                attributes: vec![],
                children: extra,
            },
        ];
        Map {
            name: "7-Summit",
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: vec![level],
                }],
            },
        }
    }

    fn load(map: &Map<'_>) -> RoomRun {
        let [x, y] = RoomRun::spawn_at(map, SUMMIT_CHECKPOINT_ROOM, 0).unwrap();
        let mut room = RoomRun::load(
            map,
            SUMMIT_CHECKPOINT_ROOM,
            NormalLocomotion {
                horizontal: PixelAxis::new(x),
                horizontal_speed: 0.0,
                vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
            },
        )
        .unwrap();
        room.enable_buffered_jump();
        room.enable_ordinary_dash();
        room.enable_spike_respawn(map).unwrap();
        room
    }

    fn rising(
        map: &Map<'_>,
        room: &mut RoomRun,
        passage: &mut SummitPassage,
        t: u32,
        ordinary: DashInput,
        crouch: DashInput,
    ) -> bool {
        let before = room.ordinary_dash.unwrap();
        let (row, phase) = passage
            .step(
                room,
                map,
                RoomInput {
                    direction: Direction::Neutral,
                    jump_held: t <= 17,
                },
                GripInput {
                    held: false,
                    motion: ClimbMotion::Up,
                },
                DashButtons { ordinary, crouch },
            )
            .unwrap();
        assert_eq!(phase, LifecycleEvent::Active);
        assert!(!row.left_bounds && row.side_exit.is_none());
        before.active.is_none() && room.ordinary_dash.unwrap().active.is_some()
    }

    #[test]
    fn two_uses_third_refused_then_ground_restores_both() {
        let map = fixture(vec![]);
        let mut room = load(&map);
        let mut passage = SummitPassage::begin(&map, &mut room).unwrap();
        for _ in 0..2 {
            let mut launches = vec![];
            for t in 1..=160 {
                let edge = matches!(t, 18 | 38 | 58);
                let button = DashInput {
                    pressed: edge,
                    held: edge,
                };
                if rising(
                    &map,
                    &mut room,
                    &mut passage,
                    t,
                    button,
                    DashInput::default(),
                ) {
                    launches.push(t);
                }
                if t == 58 {
                    assert!(!passage.reserve && !room.ordinary_dash.unwrap().charged);
                }
            }
            assert_eq!(launches, [18, 38]);
            assert_eq!(room.actor.vertical.axis.position(), 200);
            assert!(passage.reserve && room.ordinary_dash.unwrap().charged);
        }
    }

    #[test]
    fn holding_or_releasing_during_freeze_cannot_spend_the_reserve() {
        for hold in [true, false] {
            let map = fixture(vec![]);
            let mut room = load(&map);
            let mut passage = SummitPassage::begin(&map, &mut room).unwrap();
            let mut launches = vec![];
            for t in 1..=55 {
                let button = DashInput {
                    pressed: t == 18 || (t == 21 && !hold),
                    held: (hold && t >= 18) || t == 18 || t == 21,
                };
                let duck = DashInput {
                    pressed: t == 40,
                    held: t == 40,
                };
                if rising(&map, &mut room, &mut passage, t, button, duck) {
                    launches.push(t);
                }
            }
            assert_eq!(launches, [18, 40]);
            assert!(!room.ordinary_dash.unwrap().charged && !passage.reserve);
        }
    }

    #[test]
    fn stationary_contacts_survive_an_unassisted_retry() {
        let map = fixture(vec![
            entity("spinner", 95, 228),
            entity("spinner", 300, 120),
        ]);
        let mut room = load(&map);
        assert_eq!(room.temple_crystal_centers().count(), 0);
        let mut passage = SummitPassage::begin(&map, &mut room).unwrap();
        let mut deaths = 0;
        let mut spawned = 0;
        for _ in 0..220 {
            let (_, event) = passage
                .step(
                    &mut room,
                    &map,
                    RoomInput {
                        direction: Direction::Right,
                        jump_held: false,
                    },
                    GripInput::default(),
                    DashButtons::default(),
                )
                .unwrap();
            assert_eq!(
                room.temple_crystal_centers().collect::<Vec<_>>(),
                [[31, 196], [236, 88]]
            );
            if event == LifecycleEvent::Spawned {
                spawned += 1;
                assert!(passage.reserve);
            }
            if event == LifecycleEvent::Died {
                assert!(room.is_temple_crystal_respawn());
                deaths += 1;
                if deaths == 2 {
                    break;
                }
            }
        }
        assert_eq!((deaths, spawned), (2, 1));
    }

    #[test]
    fn invalid_roster_or_entry_cannot_partially_activate() {
        let mut mounted = entity("spinner", 160, 180);
        mounted
            .attributes
            .push(("attachToSolid", Value::Bool(true)));
        for bad in [
            mounted,
            entity("spinner", -1, 30),
            entity("spinner", 100, 256),
        ] {
            let map = fixture(vec![entity("spinner", 124, 168), bad]);
            let mut room = load(&map);
            assert!(SummitPassage::begin(&map, &mut room).is_err());
            assert_eq!(room.temple_crystal_centers().count(), 0);
        }
        let mut map = fixture(vec![]);
        let mut room = load(&map);
        map.name = "7H-Summit";
        assert!(SummitPassage::begin(&map, &mut room).is_err());
        map.name = "7-Summit";
        room.actor.horizontal_speed = 1.0;
        assert!(SummitPassage::begin(&map, &mut room).is_err());
    }
    fn pair(destination: &'static str) -> Map<'static> {
        let mut map = fixture(vec![]);
        let mut neighbor = fixture(vec![entity("spinner", 120, 264)]);
        let mut east = neighbor.root.children[0].children.pop().unwrap();
        for (name, value) in &mut east.attributes {
            match *name {
                "name" => *value = Value::Text(destination.into()),
                "x" => *value = Value::Int(448),
                _ => {}
            }
        }
        map.root.children[0].children.push(east);
        map
    }

    fn east_exit(map: &Map<'_>) -> (SummitPassage, RoomRun) {
        let mut room = load(map);
        let mut passage = SummitPassage::begin(map, &mut room).unwrap();
        assert!(passage
            .follow(&room, map, SideExit::Left)
            .unwrap()
            .is_none());
        assert!(passage.follow(&room, map, SideExit::Right).is_err());
        for _ in 0..350 {
            let (row, event) = passage
                .step(
                    &mut room,
                    map,
                    RoomInput {
                        direction: Direction::Right,
                        jump_held: false,
                    },
                    GripInput::default(),
                    DashButtons::default(),
                )
                .unwrap();
            assert_eq!(event, LifecycleEvent::Active);
            if row.side_exit == Some(SideExit::Right) {
                return (passage, room);
            }
        }
        panic!("walk did not reach the east exit");
    }

    #[test]
    fn east_entry_preserves_actor_and_uses_the_timed_release() {
        let map = pair(EAST);
        let (mut passage, room) = east_exit(&map);
        let mut next = passage
            .follow(&room, &map, SideExit::Right)
            .unwrap()
            .unwrap();
        assert_eq!(next.actor, room.actor);
        assert_eq!(next.name, EAST);
        assert_eq!(next.temple_crystal_centers().count(), 1);
        assert_ne!(
            next.actor.horizontal.position(),
            RoomRun::spawn_at(&map, EAST, 0).unwrap()[0]
        );
        assert!(SummitPassage::begin(&map, &mut next).is_err());
        for t in 1..=41 {
            let (row, event) = passage
                .step(
                    &mut next,
                    &map,
                    RoomInput {
                        direction: Direction::Right,
                        jump_held: t == 7 || t == 41,
                    },
                    GripInput::default(),
                    DashButtons::default(),
                )
                .unwrap();
            assert_eq!(event, LifecycleEvent::Active);
            assert_eq!(next.horizontal_handoff.is_some(), t < 40);
            assert_eq!(row.motion.jumped, t == 41);
        }
        assert!(passage
            .follow(&next, &map, SideExit::Right)
            .unwrap()
            .is_none());
    }

    fn third_fixture(destination: &'static str) -> Map<'static> {
        let mut map = pair(EAST);
        let mut room = fixture(vec![entity("spinner", 104, 264)]);
        let mut third = room.root.children[0].children.pop().unwrap();
        for (name, value) in &mut third.attributes {
            match *name {
                "name" => *value = Value::Text(destination.into()),
                "x" => *value = Value::Int(960),
                _ => {}
            }
        }
        map.root.children[0].children.push(third);
        map
    }

    fn earn_east_exit(passage: &mut SummitPassage, map: &Map<'_>, room: &mut RoomRun) {
        for _ in 0..440 {
            let (row, event) = passage
                .step(
                    room,
                    map,
                    RoomInput {
                        direction: Direction::Right,
                        jump_held: false,
                    },
                    GripInput::default(),
                    DashButtons::default(),
                )
                .unwrap();
            assert_eq!(event, LifecycleEvent::Active);
            if row.side_exit == Some(SideExit::Right) {
                return;
            }
        }
        panic!("expected a physically earned fixture exit");
    }

    #[test]
    fn opted_third_room_follows_second_timed_seam_only() {
        let map = third_fixture(ONWARD);
        for enabled in [false, true] {
            let mut first = load(&map);
            let mut passage = if enabled {
                SummitPassage::begin_onward(&map, &mut first)
            } else {
                SummitPassage::begin(&map, &mut first)
            }
            .unwrap();
            earn_east_exit(&mut passage, &map, &mut first);
            let mut second = passage
                .follow(&first, &map, SideExit::Right)
                .unwrap()
                .unwrap();
            assert_eq!(second.name, EAST);
            assert_eq!(second.actor, first.actor);
            earn_east_exit(&mut passage, &map, &mut second);
            assert!(passage
                .follow(&second, &map, SideExit::Up)
                .unwrap()
                .is_none());
            let third = passage.follow(&second, &map, SideExit::Right).unwrap();
            if !enabled {
                assert!(third.is_none());
                continue;
            }
            let mut third = third.unwrap();
            assert_eq!(third.name, ONWARD);
            assert_eq!(third.actor, second.actor);
            assert_eq!(third.temple_crystal_centers().count(), 1);
            assert!(third.horizontal_handoff.is_some());
            assert!(SummitPassage::begin_onward(&map, &mut third).is_err());
            assert!(passage.follow(&third, &map, SideExit::Right).is_err());
            let mut first_default = load(&map);
            let mut default = SummitPassage::begin(&map, &mut first_default).unwrap();
            assert!(default
                .step(
                    &mut third,
                    &map,
                    RoomInput {
                        direction: Direction::Right,
                        jump_held: false
                    },
                    GripInput::default(),
                    DashButtons::default(),
                )
                .is_err());
        }
    }

    fn fourth_fixture(destination: &'static str) -> Map<'static> {
        let mut map = third_fixture(ONWARD);
        let mut room = fixture(vec![entity("spinner", 104, 264)]);
        let mut fourth = room.root.children[0].children.pop().unwrap();
        for (name, value) in &mut fourth.attributes {
            match *name {
                "name" => *value = Value::Text(destination.into()),
                "x" => *value = Value::Int(1472),
                _ => {}
            }
        }
        map.root.children[0].children.push(fourth);
        map
    }

    fn from_third(map: &Map<'_>) -> (SummitPassage, RoomRun) {
        let mut first = load(map);
        let mut passage = SummitPassage::begin_onward(map, &mut first).unwrap();
        earn_east_exit(&mut passage, map, &mut first);
        let mut second = passage
            .follow(&first, map, SideExit::Right)
            .unwrap()
            .unwrap();
        earn_east_exit(&mut passage, map, &mut second);
        let third = passage
            .follow(&second, map, SideExit::Right)
            .unwrap()
            .unwrap();
        (passage, third)
    }

    #[test]
    fn only_earned_third_east_exit_admits_the_timed_receiving_visit() {
        let map = fourth_fixture(RECEIVER);
        let (mut passage, mut third) = from_third(&map);
        assert!(passage.follow(&third, &map, SideExit::Right).is_err());
        let mut default_room = load(&map);
        let default = SummitPassage::begin(&map, &mut default_room).unwrap();
        earn_east_exit(&mut passage, &map, &mut third);
        assert!(default
            .follow(&third, &map, SideExit::Right)
            .unwrap()
            .is_none());
        assert!(passage
            .follow(&third, &map, SideExit::Left)
            .unwrap()
            .is_none());
        assert!(passage
            .follow(&third, &map, SideExit::Up)
            .unwrap()
            .is_none());
        let mut fourth = passage
            .follow(&third, &map, SideExit::Right)
            .unwrap()
            .unwrap();
        assert_eq!(fourth.name, RECEIVER);
        assert_eq!(fourth.actor, third.actor);
        assert_eq!(fourth.temple_crystal_centers().count(), 1);
        assert!(fourth.floor_springs.is_none());
        for t in 1..=41 {
            let (row, event) = passage
                .step(
                    &mut fourth,
                    &map,
                    RoomInput {
                        direction: Direction::Right,
                        jump_held: t == 7 || t == 41,
                    },
                    GripInput::default(),
                    DashButtons::default(),
                )
                .unwrap();
            assert_eq!(event, LifecycleEvent::Active);
            assert_eq!(fourth.horizontal_handoff.is_some(), t < 40);
            assert_eq!(row.motion.jumped, t == 41);
        }
        assert!(passage.follow(&fourth, &map, SideExit::Right).is_err());
    }

    fn fifth_fixture(destination: &'static str) -> Map<'static> {
        let mut map = fourth_fixture(RECEIVER);
        let mut fixture_room = fixture(vec![entity("spinner", 104, 264)]);
        let mut fifth = fixture_room.root.children[0].children.pop().unwrap();
        for (name, value) in &mut fifth.attributes {
            match *name {
                "name" => *value = Value::Text(destination.into()),
                "x" => *value = Value::Int(1792),
                _ => {}
            }
        }
        map.root.children[0].children.push(fifth);
        map
    }

    #[test]
    fn fifth_room_requires_the_earned_east_exit_and_releases_the_same_actor() {
        for destination in [FIFTH, "lvl_unexpected"] {
            let map = fifth_fixture(destination);
            let (mut passage, mut third) = from_third(&map);
            earn_east_exit(&mut passage, &map, &mut third);
            let mut fourth = passage
                .follow(&third, &map, SideExit::Right)
                .unwrap()
                .unwrap();
            assert!(passage.follow(&fourth, &map, SideExit::Right).is_err());
            earn_east_exit(&mut passage, &map, &mut fourth);
            let mut first = load(&map);
            let default = SummitPassage::begin(&map, &mut first).unwrap();
            assert!(default
                .follow(&fourth, &map, SideExit::Right)
                .unwrap()
                .is_none());
            for wrong in [SideExit::Left, SideExit::Up, SideExit::Down] {
                assert!(passage.follow(&fourth, &map, wrong).unwrap().is_none());
            }
            let candidate = passage.follow(&fourth, &map, SideExit::Right);
            if destination != FIFTH {
                assert!(candidate.is_err());
                continue;
            }
            let mut fifth = candidate.unwrap().unwrap();
            assert_eq!(fifth.name, FIFTH);
            assert_eq!(fifth.actor, fourth.actor);
            assert_eq!(fifth.temple_crystal_centers().count(), 1);
            assert!(fifth.floor_springs.is_none());
            for tick in 1..=41 {
                let (row, phase) = passage
                    .step(
                        &mut fifth,
                        &map,
                        RoomInput {
                            direction: Direction::Right,
                            jump_held: tick == 6 || tick == 41,
                        },
                        GripInput::default(),
                        DashButtons::default(),
                    )
                    .unwrap();
                assert_eq!(phase, LifecycleEvent::Active);
                assert_eq!(fifth.horizontal_handoff.is_some(), tick < 40);
                assert_eq!(row.motion.jumped, tick == 41);
            }
            assert!(passage.follow(&fifth, &map, SideExit::Right).is_err());
        }
    }

    #[test]
    fn fifth_and_sixth_passages_mount_only_owned_launches_and_require_earned_seams() {
        for (name, destination) in [
            ("neighbor-not-sixth", SEVENTH),
            (SIXTH, "neighbor-not-seventh"),
            (SIXTH, SEVENTH),
        ] {
            let mut map = fifth_fixture(FIFTH);
            for level in &mut map.root.children[0].children {
                for (key, value) in &mut level.attributes {
                    if *key == "y" {
                        *value = Value::Int(-1048);
                    }
                }
            }
            // Keep the synthetic track flat. Only the entity identifiers and
            // world anchors identify the launch owners under test.
            let entities = &mut map.root.children[0].children[4].children[1].children;
            for (id, kind, x, y) in [
                (26, "wallSpringLeft", 2072, -816),
                (25, "wallSpringRight", 2144, -784),
            ] {
                let mut spring = entity(kind, x - 1792, y + 1048);
                spring.attributes.push(("id", Value::Int(id)));
                entities.push(spring);
            }
            let mut source = fixture(vec![entity("spinner", 104, 264)]);
            let mut sixth = source.root.children[0].children.pop().unwrap();
            for (key, value) in &mut sixth.attributes {
                match *key {
                    "name" => *value = Value::Text(name.into()),
                    "x" => *value = Value::Int(2304),
                    "y" => *value = Value::Int(-1048),
                    _ => {}
                }
            }
            let mut wall = entity("wallSpringLeft", 384, 48);
            wall.attributes.push(("id", Value::Int(58)));
            sixth.children[1].children.push(wall);
            map.root.children[0].children.push(sixth);

            let mut seventh = fixture(vec![entity("spinner", 104, 264)]).root.children[0]
                .children
                .pop()
                .unwrap();
            for (key, value) in &mut seventh.attributes {
                match *key {
                    "name" => *value = Value::Text(destination.into()),
                    "x" => *value = Value::Int(2816),
                    "y" => *value = Value::Int(-1048),
                    _ => {}
                }
            }
            map.root.children[0].children.push(seventh);
            let (mut passage, mut room) = from_third(&map);
            for _ in 0..2 {
                earn_east_exit(&mut passage, &map, &mut room);
                room = passage
                    .follow(&room, &map, SideExit::Right)
                    .unwrap()
                    .unwrap();
            }
            assert_eq!(room.name, FIFTH);
            assert!(room.floor_springs.is_some());
            assert!(passage.follow(&room, &map, SideExit::Right).is_err());
            assert!(passage
                .follow(&room, &map, SideExit::Left)
                .unwrap()
                .is_none());
            earn_east_exit(&mut passage, &map, &mut room);
            let mut first = load(&map);
            let default = SummitPassage::begin(&map, &mut first).unwrap();
            assert!(default
                .follow(&room, &map, SideExit::Right)
                .unwrap()
                .is_none());
            let next = passage.follow(&room, &map, SideExit::Right);
            if name != SIXTH {
                assert!(next.is_err());
                continue;
            }
            let mut next = next.unwrap().unwrap();
            assert_eq!(next.name, SIXTH);
            assert_eq!(next.actor, room.actor);
            assert!(next.horizontal_handoff.is_some());
            assert_eq!(next.temple_crystal_centers().count(), 1);
            assert!(next.floor_springs.is_some());
            assert!(passage.follow(&next, &map, SideExit::Right).is_err());
            earn_east_exit(&mut passage, &map, &mut next);
            assert!(default
                .follow(&next, &map, SideExit::Right)
                .unwrap()
                .is_none());
            for wrong in [SideExit::Left, SideExit::Up, SideExit::Down] {
                assert!(passage.follow(&next, &map, wrong).unwrap().is_none());
            }
            let received = passage.follow(&next, &map, SideExit::Right);
            if destination != SEVENTH {
                assert!(received.is_err());
                continue;
            }
            let received = received.unwrap().unwrap();
            assert_eq!(received.name, SEVENTH);
            assert_eq!(received.actor, next.actor);
            assert!(received.horizontal_handoff.is_some());
            assert_eq!(received.temple_crystal_centers().count(), 1);
            assert!(received.floor_springs.is_none());
        }
    }

    #[test]
    fn earned_receiving_room_launches_only_its_four_owned_wall_springs() {
        let mut map = fourth_fixture(RECEIVER);
        // Keep the invented walkable seams intact while placing the
        // receiver around the world coordinates used by its owner keys.
        for level in &mut map.root.children[0].children {
            for (name, value) in &mut level.attributes {
                match (*name, value) {
                    ("x", Value::Int(x)) => *x -= 192,
                    ("y", Value::Int(y)) => *y = -912,
                    _ => {}
                }
            }
        }
        let markers = [
            (12, "wallSpringRight", 1352, -728, -240.0),
            (17, "wallSpringLeft", 1384, -720, 240.0),
            (15, "wallSpringRight", 1624, -728, -240.0),
            (18, "wallSpringLeft", 1656, -704, 240.0),
            (99, "wallSpringRight", 1744, -718, 0.0),
        ];
        let entities = &mut map.root.children[0].children[3].children[1].children;
        for (id, name, x, y, _) in markers {
            let mut spring = entity(name, x - 1280, y + 912);
            spring.attributes.push(("id", Value::Int(id)));
            entities.push(spring);
        }
        let idle = RoomInput {
            direction: Direction::Neutral,
            jump_held: false,
        };
        for (id, _, x, y, expected) in markers {
            let (mut passage, mut third) = from_third(&map);
            earn_east_exit(&mut passage, &map, &mut third);
            let mut fourth = passage
                .follow(&third, &map, SideExit::Right)
                .unwrap()
                .unwrap();
            assert_eq!(fourth.name, RECEIVER);
            for _ in 0..40 {
                passage
                    .step(
                        &mut fourth,
                        &map,
                        idle,
                        GripInput::default(),
                        DashButtons::default(),
                    )
                    .unwrap();
            }
            assert!(fourth.horizontal_handoff.is_none());
            // The seam is earned normally; only the contact pose is seeded,
            // so this checks ownership rather than a full room route.
            fourth.actor = NormalLocomotion {
                horizontal: PixelAxis::new(x),
                horizontal_speed: 0.0,
                vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
            };
            let (_, event) = passage
                .step(
                    &mut fourth,
                    &map,
                    idle,
                    GripInput::default(),
                    DashButtons::default(),
                )
                .unwrap();
            assert_eq!(event, LifecycleEvent::Active);
            assert_eq!(fourth.actor.horizontal_speed, expected, "marker {id}");
        }
    }

    #[test]
    fn unexpected_fourth_receiver_fails_closed_even_after_earned_east_exit() {
        let map = fourth_fixture("unrelated-room");
        let (mut passage, mut third) = from_third(&map);
        earn_east_exit(&mut passage, &map, &mut third);
        assert!(passage.follow(&third, &map, SideExit::Right).is_err());
    }

    #[test]
    fn third_room_wall_mount_uses_only_fresh_directional_ownership() {
        for charged in [false, true] {
            for sign in [-1, 1] {
                let mut map = third_fixture(ONWARD);
                let entities = &mut map.root.children[0].children[2].children[1].children;
                let kind = if sign > 0 {
                    "wallSpringLeft"
                } else {
                    "wallSpringRight"
                };
                entities.push(entity(kind, 150, 140));
                entities.push(entity("spring", 150, 180));

                let mut room = load(&map);
                let mut passage = SummitPassage::begin_onward(&map, &mut room).unwrap();
                assert!(room.floor_springs.is_none());
                earn_east_exit(&mut passage, &map, &mut room);
                room = passage
                    .follow(&room, &map, SideExit::Right)
                    .unwrap()
                    .unwrap();
                assert!(room.floor_springs.is_none());
                earn_east_exit(&mut passage, &map, &mut room);
                room = passage
                    .follow(&room, &map, SideExit::Right)
                    .unwrap()
                    .unwrap();
                assert_eq!(room.spring_rectangles().count(), 0);
                assert!(!room.floor_springs.as_ref().unwrap().has_floor);
                let idle = RoomInput {
                    direction: Direction::Neutral,
                    jump_held: false,
                };
                for _ in 0..40 {
                    passage
                        .step(
                            &mut room,
                            &map,
                            idle,
                            GripInput::default(),
                            DashButtons::default(),
                        )
                        .unwrap();
                }
                assert!(room.horizontal_handoff.is_none());
                // Set an invented pose inside the independently mounted wall,
                // away from all hazards and the regular ground refill.
                room.actor = NormalLocomotion {
                    horizontal: PixelAxis::new(1110),
                    horizontal_speed: 0.0,
                    vertical: NormalVertical::new(PixelAxis::new(108), 0.0),
                };
                passage.reserve = false;
                room.ordinary_dash.as_mut().unwrap().charged = charged;
                let (_, step) = passage
                    .step(
                        &mut room,
                        &map,
                        idle,
                        GripInput::default(),
                        DashButtons::default(),
                    )
                    .unwrap();
                assert_eq!(step, LifecycleEvent::Active);
                assert_eq!(room.actor.horizontal_speed, sign as f32 * 240.0);
                assert_eq!(room.actor.vertical.speed, -140.0);
                assert!(passage.reserve && room.ordinary_dash.unwrap().charged);
                assert!(!room.floor_springs.as_ref().unwrap().wall_launched);

                // Next tick, not in overlap any more, must not reuse receipt.
                passage.reserve = false;
                passage
                    .step(
                        &mut room,
                        &map,
                        idle,
                        GripInput::default(),
                        DashButtons::default(),
                    )
                    .unwrap();
                assert!(!passage.reserve);

                // Exercise the real Spawned branch without inventing a hazard.
                room.recovery = super::super::Recovery::Absent {
                    ticks: 1,
                    spawn: RoomRun::spawn_at(&map, ONWARD, 0).unwrap(),
                    fell: false,
                };
                let (_, step) = passage
                    .step(
                        &mut room,
                        &map,
                        idle,
                        GripInput::default(),
                        DashButtons::default(),
                    )
                    .unwrap();
                assert_eq!(step, LifecycleEvent::Spawned);
                assert!(passage.reserve);
                assert_eq!(room.spring_rectangles().count(), 0);
                assert!(!room.floor_springs.as_ref().unwrap().wall_launched);
                for remaining in (0..=super::super::RESPAWN_LOCK_TICKS).rev() {
                    let (_, event) = passage
                        .step(
                            &mut room,
                            &map,
                            idle,
                            GripInput::default(),
                            DashButtons::default(),
                        )
                        .unwrap();
                    assert_eq!(
                        event,
                        if remaining == 0 {
                            LifecycleEvent::ControlsReady
                        } else {
                            LifecycleEvent::Recovering
                        }
                    );
                }
                room.actor = NormalLocomotion {
                    horizontal: PixelAxis::new(1110),
                    horizontal_speed: 0.0,
                    vertical: NormalVertical::new(PixelAxis::new(108), 0.0),
                };
                passage.reserve = false;
                passage
                    .step(
                        &mut room,
                        &map,
                        idle,
                        GripInput::default(),
                        DashButtons::default(),
                    )
                    .unwrap();
                assert_eq!(room.actor.horizontal_speed, sign as f32 * 240.0);
                assert!(passage.reserve);
            }
        }
    }

    #[test]
    fn third_room_rejects_an_unrelated_mapped_neighbor() {
        let map = third_fixture("other");
        let mut first = load(&map);
        let mut passage = SummitPassage::begin_onward(&map, &mut first).unwrap();
        earn_east_exit(&mut passage, &map, &mut first);
        let mut second = passage
            .follow(&first, &map, SideExit::Right)
            .unwrap()
            .unwrap();
        earn_east_exit(&mut passage, &map, &mut second);
        assert!(passage.follow(&second, &map, SideExit::Right).is_err());
    }

    #[test]
    fn unrelated_neighbor_cannot_replace_the_summit_destination() {
        let map = pair("other");
        let (passage, room) = east_exit(&map);
        assert!(passage.follow(&room, &map, SideExit::Right).is_err());
    }

    #[test]
    fn collecting_a_refill_after_both_uses_restores_both_in_flight() {
        for pickup in [false, true] {
            let map = fixture(if pickup {
                vec![entity("refill", 64, 136)]
            } else {
                vec![]
            });
            let mut room = load(&map);
            room.enable_dash_refills(&map).unwrap();
            let mut passage = SummitPassage::begin(&map, &mut room).unwrap();
            for t in 1..=55 {
                let edge = t == 18 || t == 38;
                rising(
                    &map,
                    &mut room,
                    &mut passage,
                    t,
                    DashInput {
                        pressed: edge,
                        held: edge,
                    },
                    DashInput::default(),
                );
            }
            assert_eq!(room.dash_refill_markers().count(), 0);
            assert_eq!(passage.reserve, pickup);
            let mut launches = vec![];
            for t in 56..=98 {
                let edge = matches!(t, 58 | 78 | 98);
                let before = room.ordinary_dash.unwrap();
                let (row, event) = passage
                    .step(
                        &mut room,
                        &map,
                        RoomInput {
                            direction: Direction::Right,
                            jump_held: false,
                        },
                        GripInput::default(),
                        DashButtons {
                            ordinary: DashInput {
                                pressed: edge,
                                held: edge,
                            },
                            ..Default::default()
                        },
                    )
                    .unwrap();
                assert_eq!(event, LifecycleEvent::Active);
                if row.motion.before_move_grounded {
                    break;
                }
                if before.active.is_none() && room.ordinary_dash.unwrap().active.is_some() {
                    launches.push(t);
                }
            }
            assert_eq!(launches, if pickup { vec![58, 78] } else { vec![] });
        }
    }
}
