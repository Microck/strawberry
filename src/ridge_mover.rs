//! Collision and rider-steered travel for Golden Ridge's arrow blocks.

use crate::{
    map::{Node, Value},
    movement::PixelAxis,
    room_collision::{coord, SolidRect},
    terrain::TerrainError,
};

#[derive(Clone, Copy)]
enum Phase {
    Idle,
    Starting(f32),
    Moving,
    Breaking(f32),
    Absent(f32),
}

#[derive(Clone, Copy)]
pub(crate) struct RidgeMover {
    home: SolidRect,
    offset: [PixelAxis; 2],
    primary: usize,
    sign: i32,
    can_steer: bool,
    steer_wait: f32,
    cruise: f32,
    speed: f32,
    stalled: f32,
    phase: Phase,
}

impl RidgeMover {
    pub(crate) fn load(room: &Node<'_>) -> Result<Vec<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid arrow block geometry");
        room.children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|n| &n.children)
            .filter(|n| n.name == "moveBlock")
            .map(|n| {
                let coord_at = |k| coord(n, k).filter(|v| v.unsigned_abs() <= 1_000_000);
                let dim = |k| coord(n, k).filter(|v| (1..=16_384).contains(v));
                let left = coord_at("x").ok_or(BAD)?;
                let top = coord_at("y").ok_or(BAD)?;
                let home = SolidRect {
                    left,
                    top,
                    right: left + dim("width").ok_or(BAD)?,
                    bottom: top + dim("height").ok_or(BAD)?,
                };
                let (primary, sign) = match n.attributes.iter().find(|(k, _)| *k == "direction") {
                    None => (0, 1),
                    Some((_, Value::Text(v))) => match v.as_ref() {
                        "Left" => (0, -1),
                        "Right" => (0, 1),
                        "Up" => (1, -1),
                        "Down" => (1, 1),
                        _ => return Err(BAD),
                    },
                    _ => return Err(BAD),
                };
                let fast = n
                    .attributes
                    .iter()
                    .any(|(k, v)| *k == "fast" && *v == Value::Bool(true));
                Ok(Self {
                    home,
                    offset: [PixelAxis::new(0); 2],
                    primary,
                    sign,
                    can_steer: n
                        .attributes
                        .iter()
                        .any(|(k, v)| *k == "canSteer" && *v == Value::Bool(true)),
                    steer_wait: 0.2,
                    cruise: if fast { 75.0 } else { 60.0 },
                    speed: 0.0,
                    stalled: 0.0,
                    phase: Phase::Idle,
                })
            })
            .collect()
    }

    fn at(self, [x, y]: [i32; 2]) -> SolidRect {
        SolidRect {
            left: self.home.left + x,
            top: self.home.top + y,
            right: self.home.right + x,
            bottom: self.home.bottom + y,
        }
    }

    pub(crate) fn home(self) -> SolidRect {
        self.home
    }

    pub(crate) fn solid(self) -> Option<SolidRect> {
        (!matches!(self.phase, Phase::Absent(_)))
            .then(|| self.at(self.offset.map(PixelAxis::position)))
    }

    pub(crate) fn vertical(self) -> bool {
        self.primary == 1
    }

    /// Intermediate solid positions let the room carry riders in move order.
    pub(crate) fn step(
        &mut self,
        rider: bool,
        steering: Option<i32>,
        dt: f32,
        blocked: impl Fn(SolidRect) -> bool,
        player: SolidRect,
        protect_rider: impl Fn(SolidRect, SolidRect) -> bool,
    ) -> Option<[Option<SolidRect>; 3]> {
        let mut path = [None; 3];
        self.phase = match self.phase {
            Phase::Idle if rider => Phase::Starting(0.2),
            Phase::Idle => Phase::Idle,
            Phase::Starting(remaining) if remaining > 0.0 => Phase::Starting(remaining - dt),
            Phase::Starting(_) | Phase::Moving => {
                self.speed = (self.speed + 300.0 * dt).min(self.cruise);
                let steering = if self.can_steer {
                    if let Some(axis) = steering {
                        self.steer_wait = (self.steer_wait - dt).max(0.0);
                        if self.steer_wait == 0.0 {
                            axis
                        } else {
                            0
                        }
                    } else {
                        self.steer_wait = 0.2;
                        0
                    }
                } else {
                    0
                };
                // On the fixed simulation tick the block can turn the full
                // 45 degrees inside one update.
                let distance = self.speed * dt;
                let distance = if steering == 0 {
                    distance
                } else {
                    distance * std::f32::consts::FRAC_1_SQRT_2
                };
                let secondary = 1 - self.primary;
                let travel = self.move_axis(self.primary, distance * self.sign as f32, &blocked)?;
                let still_blocked = if travel.blocked {
                    let before = self.solid()?;
                    if let Some(after_side) = self.try_corner(&blocked)? {
                        path[0] = Some(before);
                        path[1] = Some(after_side);
                        false
                    } else {
                        true
                    }
                } else {
                    false
                };
                if steering != 0 {
                    let before_secondary = self.solid()?;
                    let home = *self;
                    let mut position = self.offset.map(PixelAxis::position);
                    let mut intended = self.offset[secondary];
                    let delta = intended.advance(distance * steering as f32)?;
                    let mut accepted = position[secondary];
                    for _ in 0..delta.unsigned_abs() {
                        position[secondary] = accepted.checked_add(delta.signum())?;
                        let goal = home.at(position);
                        if position[secondary].unsigned_abs() > 32_768 || blocked(goal) {
                            break;
                        }
                        if protect_rider(before_secondary, goal) {
                            break;
                        }
                        accepted = position[secondary];
                    }
                    if accepted != self.offset[secondary].position() {
                        path[2] = Some(before_secondary);
                    }
                    self.offset[secondary] =
                        PixelAxis::from_snapshot(accepted, intended.remainder())?;
                }
                self.stalled = if still_blocked {
                    self.stalled + dt
                } else {
                    0.0
                };
                if self.stalled >= 0.15 {
                    Phase::Breaking(0.2)
                } else {
                    Phase::Moving
                }
            }
            Phase::Breaking(remaining) if remaining > 0.0 => Phase::Breaking(remaining - dt),
            Phase::Breaking(_) => Phase::Absent(2.2),
            Phase::Absent(remaining) if remaining > 0.0 => Phase::Absent(remaining - dt),
            Phase::Absent(_)
                if blocked(self.home)
                    || self
                        .home
                        .overlaps(player.left, player.top, player.right, player.bottom) =>
            {
                Phase::Absent(0.0)
            }
            Phase::Absent(_) => {
                self.offset = [PixelAxis::new(0); 2];
                self.steer_wait = 0.2;
                self.stalled = 0.0;
                self.speed = 0.0;
                Phase::Idle
            }
        };
        Some(path)
    }

    // A blocked forward step can use a small perpendicular correction.
    // Both the lateral path and forward destination must be clear. Keep
    // the two displacements separate for riders and nearby actors.
    fn try_corner(&mut self, blocked: impl Fn(SolidRect) -> bool) -> Option<Option<SolidRect>> {
        let secondary = 1 - self.primary;
        let start = self.offset.map(PixelAxis::position);
        for amount in 1..=3 {
            for side in [amount, -amount] {
                let mut next = start;
                next[self.primary] += self.sign;
                next[secondary] += side;
                if next.iter().any(|v| v.unsigned_abs() > 32_768) || blocked(self.at(next)) {
                    continue;
                }
                if (1..=amount).any(|distance| {
                    let mut lateral = start;
                    lateral[secondary] += distance * side.signum();
                    blocked(self.at(lateral))
                }) {
                    continue;
                }
                self.offset[secondary] =
                    PixelAxis::from_snapshot(next[secondary], self.offset[secondary].remainder())?;
                let after_side = self.solid()?;
                self.offset[self.primary] = PixelAxis::from_snapshot(
                    next[self.primary],
                    self.offset[self.primary].remainder(),
                )?;
                return Some(Some(after_side));
            }
        }
        Some(None)
    }

    fn move_axis(
        &mut self,
        axis: usize,
        distance: f32,
        blocked: impl Fn(SolidRect) -> bool,
    ) -> Option<crate::movement::AxisMove> {
        let geometry = *self;
        let mut position = self.offset.map(PixelAxis::position);
        self.offset[axis].advance_until_blocked(distance, |shift| {
            position[axis] = shift;
            shift.unsigned_abs() > 32_768 || blocked(geometry.at(position))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room_run::REFERENCE_DT;

    fn block(can_steer: bool) -> RidgeMover {
        RidgeMover {
            home: SolidRect {
                left: 16,
                top: 16,
                right: 32,
                bottom: 24,
            },
            offset: [PixelAxis::new(0); 2],
            primary: 0,
            sign: 1,
            can_steer,
            steer_wait: 0.2,
            cruise: 60.0,
            speed: 0.0,
            stalled: 0.0,
            phase: Phase::Idle,
        }
    }

    fn away() -> SolidRect {
        SolidRect {
            left: 0,
            top: 0,
            right: 8,
            bottom: 8,
        }
    }

    #[test]
    fn only_a_steerable_block_turns_after_the_rider_delay() {
        let mut steerable = block(true);
        let mut fixed = block(false);
        for _ in 0..24 {
            for b in [&mut steerable, &mut fixed] {
                b.step(
                    true,
                    Some(-1),
                    REFERENCE_DT,
                    |_| false,
                    away(),
                    |_, _| false,
                )
                .unwrap();
                assert_eq!(b.solid().unwrap().top, 16);
            }
        }
        for b in [&mut steerable, &mut fixed] {
            b.step(
                true,
                Some(-1),
                REFERENCE_DT,
                |_| false,
                away(),
                |_, _| false,
            )
            .unwrap();
        }
        assert_eq!(steerable.solid().unwrap().top, 15);
        assert_eq!(fixed.solid().unwrap().top, 16);
        let before = steerable.solid().unwrap();
        for _ in 0..20 {
            steerable
                .step(false, None, REFERENCE_DT, |_| false, away(), |_, _| false)
                .unwrap();
        }
        assert_eq!(steerable.solid().unwrap().top, before.top);
        assert_eq!(steerable.solid().unwrap().left, before.left + 20);
    }

    #[test]
    fn a_secondary_wall_does_not_count_as_a_forward_crash() {
        let mut mover = block(true);
        for _ in 0..80 {
            mover
                .step(
                    true,
                    Some(-1),
                    REFERENCE_DT,
                    |rect| rect.top < 12,
                    away(),
                    |_, _| false,
                )
                .unwrap();
        }
        let sliding = mover.solid().unwrap();
        assert_eq!(sliding.top, 12);
        assert!(sliding.left > 60);
        assert!(matches!(mover.phase, Phase::Moving));
    }

    #[test]
    fn primary_step_uses_nearest_corner_and_prefers_positive_on_a_tie() {
        let mut mover = block(false);
        mover.speed = 60.0;
        mover.phase = Phase::Moving;
        let home = mover.home();
        let path = mover
            .step(
                false,
                None,
                REFERENCE_DT,
                |rect| rect.left > 16 && (14..=18).contains(&rect.top),
                away(),
                |_, _| false,
            )
            .unwrap();
        assert_eq!(path[0], Some(home));
        let side = path[1].unwrap();
        assert_eq!((side.left, side.top), (16, 19));
        let arrived = mover.solid().unwrap();
        assert_eq!((arrived.left, arrived.top), (17, 19));
        assert_eq!(mover.stalled, 0.0);
    }

    #[test]
    fn primary_collision_does_not_skip_an_obstacle_needing_four_pixels() {
        let mut mover = block(false);
        mover.speed = 60.0;
        mover.phase = Phase::Moving;
        let home = mover.home();
        for _ in 0..15 {
            mover
                .step(
                    false,
                    None,
                    REFERENCE_DT,
                    |rect| rect.left > 16 && (13..=19).contains(&rect.top),
                    away(),
                    |_, _| false,
                )
                .unwrap();
            assert_eq!(mover.solid(), Some(home));
        }
        assert!(matches!(mover.phase, Phase::Breaking(_)));
    }

    #[test]
    fn vertical_corner_intermediate_clearance() {
        for sign in [-1, 1] {
            for rear in [false, true] {
                let mut mover = block(false);
                mover.primary = 1;
                mover.sign = sign;
                mover.speed = 60.0;
                mover.phase = Phase::Moving;
                let home = mover.home();
                let blocked = |rect: SolidRect| {
                    let x = rect.left - home.left;
                    let y = rect.top - home.top;
                    (y * sign > 0 && x.abs() < 2) || (rear && y == 0 && x.abs() == 1)
                };
                let path = mover
                    .step(true, None, REFERENCE_DT, blocked, away(), |_, _| false)
                    .unwrap();
                if rear {
                    assert_eq!(mover.solid(), Some(home), "vertical sign {sign}");
                } else {
                    assert_eq!(path[1].unwrap().left, home.left + 2);
                    let arrived = mover.solid().unwrap();
                    assert_eq!(
                        (arrived.left, arrived.top),
                        (home.left + 2, home.top + sign)
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod corner_in_room {
    use crate::{
        locomotion::NormalLocomotion,
        map::{Map, Node, Value},
        movement::PixelAxis,
        room_run::{GripInput, LifecycleEvent, RoomInput, RoomRun},
        vertical::NormalVertical,
    };

    #[test]
    fn corner_correction_requires_clear_lateral_leg_in_both_directions() {
        let cases = [
            ("Right", [56, -40], 23, 5, 2, 1),
            ("Left", [-72, 56], 40, 4, 7, -1),
        ];
        let mut unintended = vec![];
        for (dir, origin, left, ahead, behind, sign) in cases {
            for (rear_tile, mounted) in [(false, true), (true, false), (true, true)] {
                let mut solids = [['0'; 12]; 12];
                solids[2][ahead] = '1';
                if rear_tile {
                    solids[5][behind] = '1';
                }
                solids[10].fill('1');
                let tiles = solids
                    .into_iter()
                    .map(|r| r.into_iter().collect::<String>())
                    .collect::<Vec<_>>()
                    .join("\n");
                let room = Node {
                    name: "level",
                    attributes: vec![
                        ("name", Value::Text("lvl_invented".into())),
                        ("x", Value::Int(origin[0])),
                        ("y", Value::Int(origin[1])),
                        ("width", Value::Int(96)),
                        ("height", Value::Int(96)),
                    ],
                    children: vec![
                        Node {
                            name: "solids",
                            attributes: vec![("innerText", Value::Text(tiles.into()))],
                            children: vec![],
                        },
                        Node {
                            name: "entities",
                            attributes: vec![],
                            children: vec![Node {
                                name: "moveBlock",
                                attributes: vec![
                                    ("x", Value::Int(left)),
                                    ("y", Value::Int(22)),
                                    ("width", Value::Int(17)),
                                    ("height", Value::Int(17)),
                                    ("direction", Value::Text(dir.into())),
                                ],
                                children: vec![],
                            }],
                        },
                    ],
                };
                let map = Map {
                    name: "arrow-corner-synthetic",
                    root: Node {
                        name: "Map",
                        attributes: vec![],
                        children: vec![Node {
                            name: "levels",
                            attributes: vec![],
                            children: vec![room],
                        }],
                    },
                };
                let mut run = RoomRun::load(
                    &map,
                    "lvl_invented",
                    NormalLocomotion {
                        horizontal: PixelAxis::new(origin[0] + if mounted { left + 8 } else { 80 }),
                        horizontal_speed: 0.0,
                        vertical: NormalVertical::new(
                            PixelAxis::new(origin[1] + if mounted { 22 } else { 80 }),
                            0.0,
                        ),
                    },
                )
                .unwrap();
                let home = run.ridge_mover_rectangles().next().unwrap();
                let mut moved = None;
                for tick in 1..=28 {
                    let event = run
                        .step_with_lifecycle(
                            &map,
                            RoomInput::from_code(b'0').unwrap(),
                            GripInput::default(),
                        )
                        .unwrap()
                        .1;
                    assert_eq!(event, LifecycleEvent::Active);
                    let pos = run.ridge_mover_rectangles().next().unwrap();
                    if pos != home {
                        moved = Some((tick, pos[0] - home[0], pos[1] - home[1]));
                        assert_eq!(i64::from(run.actor.vertical.axis.position()), pos[1]);
                        break;
                    }
                }
                if !rear_tile {
                    assert_eq!(moved.map(|(_, dx, dy)| (dx, dy)), Some((sign, 2)));
                } else if !mounted {
                    assert_eq!(moved, None);
                } else if let Some(first) = moved {
                    unintended.push((dir, first));
                }
            }
        }
        assert!(
            unintended.is_empty(),
            "first through-solid correction (tick, dx, dy): {unintended:?}"
        );
    }
}
