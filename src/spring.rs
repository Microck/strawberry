//! Upward, player-usable stationary springs.

use crate::{
    locomotion::NormalLocomotion,
    map::{Node, Value},
    room_collision::coord,
    terrain::TerrainError,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FloorSpring {
    x: i32,
    pub(crate) top: i32,
}

impl FloorSpring {
    pub(crate) fn from_room(room: &Node<'_>) -> Result<Vec<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid floor spring");
        let mut springs = Vec::new();
        for entity in room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|n| &n.children)
            .filter(|node| node.name == "spring")
        {
            match entity.attributes.iter().find(|(k, _)| *k == "playerCanUse") {
                Some((_, Value::Bool(false))) => continue,
                Some((_, Value::Bool(true))) | None => {}
                _ => return Err(BAD),
            }
            let x = coord(room, "x")
                .zip(coord(entity, "x"))
                .and_then(|(origin, offset)| origin.checked_add(offset))
                .ok_or(BAD)?;
            let top = coord(room, "y")
                .zip(coord(entity, "y"))
                .and_then(|(origin, offset)| origin.checked_add(offset))
                .and_then(|y| y.checked_sub(6))
                .ok_or(BAD)?;
            springs.push(Self { x, top });
        }
        Ok(springs)
    }

    pub(crate) fn rectangle(self) -> [i64; 4] {
        let x = i64::from(self.x);
        let y = i64::from(self.top);
        [x - 8, y, x + 8, y + 6]
    }

    pub(crate) fn catches(self, actor: NormalLocomotion, crouched: bool) -> bool {
        let x = i64::from(actor.horizontal.position());
        let y = i64::from(actor.vertical.axis.position());
        let [left, top, right, bottom] = self.rectangle();
        actor.vertical.speed >= 0.0
            && x + 4 > left
            && x - 4 < right
            && y - 2 > top
            && y - if crouched { 6 } else { 11 } < bottom
    }
}

pub(crate) struct SpringSet {
    pub(crate) has_floor: bool,
    pub(crate) wall_launched: bool,
    floor: Vec<FloorSpring>,
    walls: Vec<WallSpring>,
}

impl SpringSet {
    pub(crate) fn from_room(room: &Node<'_>, has_floor: bool) -> Result<Self, TerrainError> {
        Self::from_room_with(room, has_floor, |_, _, _| true)
    }

    pub(crate) fn directional_owners(
        room: &Node<'_>,
        owners: &[(i32, i32, [i32; 2])],
    ) -> Result<Option<Self>, TerrainError> {
        let springs = Self::from_room_with(room, false, |entity, sign, position| {
            coord(entity, "id").is_some_and(|id| owners.contains(&(id, sign, position)))
        })?;
        Ok((!springs.walls.is_empty()).then_some(springs))
    }

    fn from_room_with(
        room: &Node<'_>,
        has_floor: bool,
        select: impl Fn(&Node<'_>, i32, [i32; 2]) -> bool,
    ) -> Result<Self, TerrainError> {
        let floor = if has_floor {
            FloorSpring::from_room(room)?
        } else {
            Vec::new()
        };
        let build = |walls| Self {
            floor,
            walls,
            has_floor,
            wall_launched: false,
        };
        let mut walls = Vec::new();
        let mut anchors = std::collections::BTreeSet::new();
        let mut ids = std::collections::BTreeSet::new();
        for entity in room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|n| &n.children)
        {
            let sign = match entity.name {
                "wallSpringLeft" => 1,
                "wallSpringRight" => -1,
                _ => continue,
            };
            let mut can_use = entity
                .attributes
                .iter()
                .filter(|(k, _)| *k == "playerCanUse");
            let enabled = match can_use.next().map(|(_, v)| v) {
                None | Some(Value::Bool(true)) => true,
                Some(Value::Bool(false)) => false,
                _ => {
                    return Ok(build(Vec::new()));
                }
            };
            let position = coord(room, "x").zip(coord(room, "y")).and_then(|(x, y)| {
                Some((
                    x.checked_add(coord(entity, "x")?)?,
                    y.checked_add(coord(entity, "y")?)?,
                ))
            });
            let Some((x, y)) = position else {
                return Ok(build(Vec::new()));
            };
            if can_use.next().is_some() || !entity.children.is_empty() || !anchors.insert((x, y)) {
                return Ok(build(Vec::new()));
            }
            if ["x", "y", "id"]
                .iter()
                .any(|key| entity.attributes.iter().filter(|(k, _)| k == key).count() > 1)
                || (entity.attributes.iter().any(|(k, _)| *k == "id")
                    && !coord(entity, "id").is_some_and(|id| id >= 0 && ids.insert(id)))
            {
                return Ok(build(Vec::new()));
            }
            if enabled {
                let Some(face) = x.checked_add(6 * sign) else {
                    return Ok(build(Vec::new()));
                };
                if select(entity, sign, [x, y]) {
                    walls.push(WallSpring {
                        face,
                        center: y,
                        sign,
                    });
                }
            }
        }
        Ok(build(walls))
    }

    pub(crate) fn wall(&self, actor: NormalLocomotion) -> Option<WallSpring> {
        let mut overlaps = self.walls.iter().copied().filter(|s| s.overlaps(actor));
        let spring = overlaps.next()?;
        (overlaps.next().is_none() && spring.accepts(actor.horizontal_speed)).then_some(spring)
    }
}

impl<'a> IntoIterator for &'a SpringSet {
    type Item = &'a FloorSpring;
    type IntoIter = std::slice::Iter<'a, FloorSpring>;

    fn into_iter(self) -> Self::IntoIter {
        self.floor.iter()
    }
}

#[derive(Clone, Copy)]
pub(crate) struct WallSpring {
    face: i32,
    center: i32,
    sign: i32,
}

impl WallSpring {
    fn overlaps(self, actor: NormalLocomotion) -> bool {
        let x = i64::from(actor.horizontal.position());
        let y = i64::from(actor.vertical.axis.position());
        let f = i64::from(self.face);
        let a = f - 6 * i64::from(self.sign);
        let c = i64::from(self.center);
        x + 4 > a.min(f) && x - 4 < a.max(f) && y > c - 8 && y - 11 < c + 8
    }

    fn accepts(self, speed: f32) -> bool {
        speed.is_finite() && speed * self.sign as f32 <= 240.
    }

    pub(crate) fn displacements(self, actor: NormalLocomotion) -> Option<(i32, i32)> {
        let edge = actor.horizontal.position().checked_sub(4 * self.sign)?;
        let dx = self.face.checked_sub(edge)?;
        let dy = (i64::from(self.center) - i64::from(actor.vertical.axis.position())).clamp(-4, 4);
        (1..=13)
            .contains(&dx.checked_mul(self.sign)?)
            .then_some((dx, dy as i32))
    }
}

macro_rules! wall_spring {
    ($r:expr) => {{
        use crate::{locomotion::CollisionProbe as P, movement::Direction};
        let r = $r;
        (|| -> Option<()> {
            let d = r.ordinary_dash.as_ref()?;
            if r.boost_hold.is_some()
                || r.red_booster_driving()
                || r.grip.current.is_some()
                || r.grip.wall_retention.is_some()
                || r.grip.crouched
                || r.collider_height() != 11
                || r.grip.hop_wait != 0
                || r.refill_freeze != 0
                || r.horizontal_handoff.is_some()
                || d.active.is_some()
                || d.dream_flight.is_some()
                || d.dream_hitstop != 0
                || d.dream_crash
                || d.resort_down_attack != 0.0
                || d.floor_snap_updates > 1
            {
                return None;
            }
            let s = r.floor_springs.as_ref()?.wall(r.actor)?;
            let (dx, dy) = s.displacements(r.actor)?;
            let mut a = r.actor;
            let x = a.horizontal.position();
            let blocked = |probe, x: i32, y: i32| {
                // A snap may align within this room, never cross its seam.
                !r.bounds.contains(x, y)
                    || x.checked_sub(r.bounds.left)
                        .zip(y.checked_sub(r.bounds.top))
                        .is_none_or(|(x, y)| r.collision.blocks_standing(probe, x, y))
            };
            // Alignment is an exact translation, not a velocity update.
            // Sweep a copy and retain both axes' existing fractional carry.
            let y = a.vertical.axis.position();
            let v = crate::room_run::carry_solid_rider(&mut a.vertical.axis, y, dy, |y| {
                blocked(if dy < 0 { P::Up } else { P::Down }, x, y)
            })?;
            if v != y.checked_add(dy)? {
                return None;
            }
            let h = crate::room_run::carry_solid_rider(&mut a.horizontal, x, dx, |x| {
                blocked(P::Horizontal, x, v)
            })?;
            if h != x.checked_add(dx)? {
                return None;
            }
            a.horizontal_speed = if dx > 0 { 240. } else { -240. };
            a.vertical.start_held_rise(-140.);
            r.actor = a;
            r.automatic_jump = true;
            r.grip.stamina = 110.;
            r.grip.slide_remaining = 1.2;
            r.grip.forced_direction = if dx > 0 {
                Direction::Right
            } else {
                Direction::Left
            };
            r.grip.forced_move = 0.3;
            r.grip.wall_boost = None;
            let d = r.ordinary_dash.as_mut()?;
            d.charged = true;
            d.floor_snap_updates = 0;
            r.floor_springs.as_mut()?.wall_launched = true;
            Some(())
        })()
    }};
}
pub(crate) use wall_spring;

#[cfg(test)]
mod wall_tests {
    use super::*;
    use crate::{
        map::Map,
        movement::{Direction, PixelAxis},
        room_run::{DashButtons, GripInput, LifecycleEvent, RoomInput, RoomRun},
        vertical::NormalVertical,
    };

    #[test]
    fn directional_owners_mount_only_matching_authored_markers() {
        let marker = |name, id, x| Node {
            name,
            attributes: vec![
                ("id", Value::Int(id)),
                ("x", Value::Int(x)),
                ("y", Value::Int(14)),
            ],
            children: vec![],
        };
        let mut room = Node {
            name: "level",
            attributes: vec![("x", Value::Int(-40)), ("y", Value::Int(10))],
            children: vec![Node {
                name: "entities",
                attributes: vec![],
                children: vec![
                    marker("wallSpringRight", 8, 24),
                    marker("wallSpringLeft", 9, 44),
                    marker("wallSpringRight", 10, 64),
                    marker("wallSpringLeft", 11, 84),
                ],
            }],
        };
        let spring = SpringSet::directional_owners(&room, &[(8, -1, [-16, 24])])
            .unwrap()
            .unwrap();
        assert_eq!(spring.walls.len(), 1);
        assert_eq!((spring.walls[0].face, spring.walls[0].sign), (-22, -1));
        for (id, anchor) in [(7, [-16, 24]), (8, [-17, 24]), (9, [4, 24])] {
            assert!(SpringSet::directional_owners(&room, &[(id, -1, anchor)])
                .unwrap()
                .is_none());
        }
        let both = SpringSet::directional_owners(&room, &[(8, -1, [-16, 24]), (9, 1, [4, 24])])
            .unwrap()
            .unwrap();
        assert_eq!(
            both.walls
                .iter()
                .map(|spring| (spring.face, spring.sign))
                .collect::<Vec<_>>(),
            [(-22, -1), (10, 1)]
        );
        let three = SpringSet::directional_owners(
            &room,
            &[(8, -1, [-16, 24]), (9, 1, [4, 24]), (10, -1, [24, 24])],
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            three
                .walls
                .iter()
                .map(|s| (s.face, s.sign))
                .collect::<Vec<_>>(),
            [(-22, -1), (10, 1), (18, -1)]
        );
        let other_direction =
            SpringSet::directional_owners(&room, &[(8, -1, [-16, 24]), (9, -1, [4, 24])])
                .unwrap()
                .unwrap();
        assert_eq!(other_direction.walls.len(), 1);
        room.children[0]
            .children
            .push(marker("wallSpringRight", 8, 50));
        assert!(SpringSet::directional_owners(&room, &[(8, -1, [-16, 24])])
            .unwrap()
            .is_none());
    }

    #[test]
    fn wall_alignment_keeps_valid_room_positions_and_refuses_atomically() {
        use crate::{
            map::Map,
            movement::Direction,
            room_run::{DashButtons, GripInput, LifecycleEvent, RoomInput, RoomRun},
        };

        fn node(
            name: &'static str,
            attributes: Vec<(&'static str, Value<'static>)>,
            children: Vec<Node<'static>>,
        ) -> Node<'static> {
            Node {
                name,
                attributes,
                children,
            }
        }
        fn step(map: &Map<'_>, room: &mut RoomRun) {
            let (row, event) = room
                .step_with_dash_buttons_lifecycle(
                    map,
                    RoomInput {
                        direction: Direction::Neutral,
                        jump_held: false,
                    },
                    GripInput::default(),
                    DashButtons::default(),
                )
                .expect("ordinary step remains valid");
            assert_eq!(event, LifecycleEvent::Active);
            assert!(!row.left_bounds && row.side_exit.is_none());
        }

        // The signed room spans [-80, -16) by [-48, 16). A spring
        // may align the center to the inclusive left edge, not the
        // exclusive right edge. Vertical alignment also cannot cross
        // either vertical edge, even if the horizontal destination is clear.
        for (kind, anchor_x, anchor_y, start_y, expected) in [
            ("wallSpringRight", 2, 24, -24, None),
            ("wallSpringRight", 2, 24, -26, None),
            ("wallSpringLeft", 62, 24, -24, None),
            ("wallSpringLeft", 54, 24, -24, None),
            ("wallSpringRight", 10, 24, -24, Some((-80, -24))),
            ("wallSpringLeft", 53, 24, -24, Some((-17, -24))),
            ("wallSpringLeft", 24, -2, -46, None),
            ("wallSpringLeft", 24, 64, 14, None),
            ("wallSpringRight", 24, 24, -26, Some((-66, -24))),
        ] {
            let bounds = vec![
                ("name", Value::Text("lvl_invented".into())),
                ("x", Value::Int(-80)),
                ("y", Value::Int(-48)),
                ("width", Value::Int(64)),
                ("height", Value::Int(64)),
            ];
            let spring = node(
                kind,
                vec![("x", Value::Int(anchor_x)), ("y", Value::Int(anchor_y))],
                vec![],
            );
            let room_node = node(
                "level",
                bounds,
                vec![node("entities", vec![], vec![spring])],
            );
            let map = Map {
                name: "invented signed spring room",
                root: node("Map", vec![], vec![node("levels", vec![], vec![room_node])]),
            };
            let start = NormalLocomotion {
                horizontal: PixelAxis::new(-80 + anchor_x),
                horizontal_speed: 0.0,
                vertical: NormalVertical::new(PixelAxis::new(start_y), 0.0),
            };
            let mut active = RoomRun::load(&map, "lvl_invented", start).unwrap();
            active.enable_ordinary_dash();
            active.enable_floor_springs(&map).unwrap();
            let mut control = RoomRun::load(&map, "lvl_invented", start).unwrap();
            control.enable_ordinary_dash();
            step(&map, &mut active);
            step(&map, &mut control);
            if let Some((x, y)) = expected {
                let a = active.actor;
                assert_eq!(
                    (a.horizontal.position(), a.vertical.axis.position()),
                    (x, y)
                );
                assert_eq!(a.vertical.speed, -140.0);
            } else {
                assert_eq!(
                    active.actor, control.actor,
                    "{kind} at {anchor_x},{anchor_y}"
                );
                step(&map, &mut active);
                step(&map, &mut control);
                assert_eq!(active.actor, control.actor);
            }
        }
    }

    #[test]
    fn exact_tangencies_and_signed_speed_threshold() {
        for origin in [-120, 0, 96] {
            for sign in [-1, 1] {
                let s = WallSpring {
                    face: origin + 6 * sign,
                    center: 40,
                    sign,
                };
                let mut a = NormalLocomotion {
                    horizontal: PixelAxis::new(origin - 4 * sign),
                    horizontal_speed: 0.,
                    vertical: NormalVertical::new(PixelAxis::new(40), 0.),
                };
                assert!(!s.overlaps(a));
                a.horizontal = PixelAxis::new(origin - 3 * sign);
                assert!(s.overlaps(a));
                a.vertical.axis = PixelAxis::new(32);
                assert!(!s.overlaps(a));
                a.vertical.axis = PixelAxis::new(59);
                assert!(!s.overlaps(a));
                let mul = sign as f32;
                assert!(s.accepts(240. * mul));
                assert!(!s.accepts(241. * mul));
                assert!(s.accepts(-241. * mul));
                assert!(!s.accepts(f32::NAN));
            }
        }
    }

    fn invented_spring_room(kind: &str, with_wall: bool, booster: Option<bool>) -> Map<'static> {
        let room_name = if booster == Some(true) {
            "lvl_a-03"
        } else {
            "lvl_spring"
        };
        let map_name = if booster == Some(true) {
            "5-MirrorTemple"
        } else {
            "invented"
        };
        fn group(name: &'static str, children: Vec<Node<'static>>) -> Node<'static> {
            Node {
                name,
                attributes: vec![],
                children,
            }
        }
        fn placed(name: &'static str, x: i32, y: i32) -> Node<'static> {
            Node {
                name,
                attributes: vec![("x", Value::Int(x + 160)), ("y", Value::Int(y + 64))],
                children: vec![],
            }
        }
        let mut entities = Vec::new();
        if let Some(red) = booster {
            let mut b = placed("booster", -24, 0);
            b.attributes.push(("red", Value::Bool(red)));
            entities.push(b);
        }
        if with_wall {
            let kind = match kind {
                "wallSpringLeft" => "wallSpringLeft",
                "wallSpringRight" => "wallSpringRight",
                _ => unreachable!(),
            };
            entities.push(placed(kind, if booster.is_some() { -21 } else { -20 }, 7));
        }
        let level = Node {
            name: "level",
            attributes: vec![
                ("name", Value::Text(room_name.into())),
                ("x", Value::Int(-160)),
                ("y", Value::Int(-64)),
                ("width", Value::Int(320)),
                ("height", Value::Int(192)),
            ],
            children: vec![group("entities", entities)],
        };
        Map {
            name: map_name,
            root: group("Map", vec![group("levels", vec![level])]),
        }
    }

    fn spring_runner(map: &Map<'_>, x: i32, carry: f32) -> RoomRun {
        let name = if map.name == "5-MirrorTemple" {
            "lvl_a-03"
        } else {
            "lvl_spring"
        };
        let actor = NormalLocomotion {
            horizontal: PixelAxis::from_snapshot(x, carry).unwrap(),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(7), 0.0),
        };
        let mut room = RoomRun::load(map, name, actor).unwrap();
        room.enable_ordinary_dash();
        room.enable_floor_springs(map).unwrap();
        room
    }

    fn idle_spring_tick(map: &Map<'_>, room: &mut RoomRun) {
        let (row, event) = room
            .step_with_dash_buttons_lifecycle(
                map,
                RoomInput {
                    direction: Direction::Neutral,
                    jump_held: false,
                },
                GripInput::default(),
                DashButtons::default(),
            )
            .unwrap();
        assert_eq!(event, LifecycleEvent::Active);
        assert!(!row.left_bounds && row.side_exit.is_none());
    }

    #[test]
    fn wall_snap_preserves_horizontal_and_vertical_half_pixel_carry() {
        for (kind, sign) in [("wallSpringLeft", 1), ("wallSpringRight", -1)] {
            let map = invented_spring_room(kind, true, None);
            for remainder in [-0.5, 0.0, 0.5] {
                let mut room = spring_runner(&map, -20 + sign, remainder);
                idle_spring_tick(&map, &mut room);
                assert_eq!(room.actor.horizontal.position(), -20 + 10 * sign);
                assert_eq!(room.actor.horizontal.remainder(), remainder);
                assert_eq!(room.actor.vertical.speed, -140.0);
            }
        }

        let neutral = invented_spring_room("wallSpringLeft", false, None);
        // Choose a valid starting carry whose ordinary gravity tick retains a half pixel.
        let bits = 0.249999_f32.to_bits();
        let carry = (bits - 16..=bits + 16)
            .map(f32::from_bits)
            .find(|&r| {
                let mut control = spring_runner(&neutral, -19, 0.0);
                control.actor.vertical.axis = PixelAxis::from_snapshot(7, r).unwrap();
                idle_spring_tick(&neutral, &mut control);
                control.actor.vertical.axis == PixelAxis::from_snapshot(7, 0.5).unwrap()
            })
            .unwrap();
        for goal_y in [6, 8] {
            let mut map = invented_spring_room("wallSpringLeft", true, None);
            let wall = &mut map.root.children[0].children[0].children[0].children[0];
            wall.attributes
                .iter_mut()
                .find(|(k, _)| *k == "y")
                .unwrap()
                .1 = Value::Int(goal_y + 64);
            let mut room = spring_runner(&map, -19, 0.0);
            room.actor.vertical.axis = PixelAxis::from_snapshot(7, carry).unwrap();
            idle_spring_tick(&map, &mut room);
            assert_eq!(
                room.actor.vertical.axis,
                PixelAxis::from_snapshot(goal_y, 0.5).unwrap()
            );
            assert_eq!(room.actor.vertical.speed, -140.0);
        }
    }

    #[test]
    fn green_and_red_booster_holds_own_motion_until_release() {
        for red in [false, true] {
            let with_wall = invented_spring_room("wallSpringLeft", true, Some(red));
            let without_wall = invented_spring_room("wallSpringLeft", false, Some(red));
            let mut left = spring_runner(&with_wall, -32, 0.0);
            let mut right = spring_runner(&without_wall, -32, 0.0);
            let markers = |room: &RoomRun| {
                if red {
                    room.red_booster_markers().count()
                } else {
                    room.green_booster_markers().count()
                }
            };
            assert_eq!((markers(&left), markers(&right)), (1, 1));
            for _ in 0..15 {
                idle_spring_tick(&with_wall, &mut left);
                idle_spring_tick(&without_wall, &mut right);
                assert_eq!((markers(&left), markers(&right)), (0, 0));
                assert_eq!(left.actor, right.actor);
            }
        }
    }
}
