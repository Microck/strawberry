//! Single-charge pickups in the opt-in room preview.

use crate::{
    locomotion::NormalLocomotion,
    map::{Node, Value},
    room_collision::coord,
    room_run::REFERENCE_DT,
    terrain::TerrainError,
};

#[derive(Clone, Copy, Debug)]
pub(crate) struct DashRefill {
    center: [i32; 2],
    one_use: bool,
    state: RefillState,
}

#[derive(Clone, Copy, Debug)]
enum RefillState {
    Ready,
    Cooling(f32),
    Consumed,
}

impl DashRefill {
    pub(crate) fn load_pickups(room: &Node<'_>) -> Result<Vec<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid single-charge dash refill");
        let mut pickups = Vec::new();
        for n in room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|n| &n.children)
            .filter(|n| n.name == "refill")
        {
            let flag = |name| match n.attributes.iter().find(|(k, _)| *k == name) {
                None => Ok(false),
                Some((_, Value::Bool(v))) => Ok(*v),
                _ => Err(BAD),
            };
            if flag("twoDash")? {
                continue;
            }
            let one_use = flag("oneUse")?;
            let axis = |key| {
                coord(room, key)
                    .zip(coord(n, key))
                    .and_then(|(origin, offset)| origin.checked_add(offset))
                    .ok_or(BAD)
            };
            pickups.push(Self {
                center: [axis("x")?, axis("y")?],
                one_use,
                state: RefillState::Ready,
            });
        }
        Ok(pickups)
    }

    pub(crate) fn marker(self) -> Option<[i64; 4]> {
        self.ready().then(|| {
            let [x, y] = self.center.map(i64::from);
            [x - 5, y - 5, x + 5, y + 5]
        })
    }

    pub(crate) fn touch(self, actor: NormalLocomotion, crouched: bool) -> bool {
        let [x, y] = self.center.map(i64::from);
        let px = i64::from(actor.horizontal.position());
        let py = i64::from(actor.vertical.axis.position());
        self.ready()
            && px + 4 > x - 8
            && px - 4 < x + 8
            && py > y - 6
            && py - if crouched { 6 } else { 11 } < y + 8
    }

    pub(crate) fn take(&mut self) {
        self.state = if self.one_use {
            RefillState::Consumed
        } else {
            RefillState::Cooling(2.5)
        };
    }

    pub(crate) fn advance(&mut self) {
        if let RefillState::Cooling(remaining) = self.state {
            self.state = if remaining <= REFERENCE_DT {
                RefillState::Ready
            } else {
                RefillState::Cooling(remaining - REFERENCE_DT)
            };
        }
    }

    fn ready(self) -> bool {
        matches!(self.state, RefillState::Ready)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        locomotion::NormalLocomotion,
        map::{Map, Node, Value},
        movement::PixelAxis,
        room_run::{GripInput, LifecycleEvent, RoomInput, RoomRun},
        vertical::NormalVertical,
    };

    const WIDTH: i32 = 2048;
    const HEIGHT: i32 = 768;

    fn actor(x: i32, y: i32) -> NormalLocomotion {
        NormalLocomotion {
            horizontal: PixelAxis::new(x),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
        }
    }

    fn fixture(
        name: &'static str,
        origin: [i32; 2],
        refill: Option<Option<Value<'static>>>,
    ) -> Map<'static> {
        let point = |name, x, y| Node {
            name,
            attributes: vec![("x", Value::Int(x)), ("y", Value::Int(y))],
            children: vec![],
        };
        let mut entities = vec![point("player", 44, 216), point("spikesUp", 512, 512)];
        if let Some(flag) = refill {
            let mut pickup = point("refill", 54, 208);
            if let Some(flag) = flag {
                pickup.attributes.push(("oneUse", flag));
            }
            entities.push(pickup);
        }
        Map {
            name,
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: vec![Node {
                        name: "level",
                        attributes: vec![
                            ("name", Value::Text("lvl_invented".into())),
                            ("x", Value::Int(origin[0])),
                            ("y", Value::Int(origin[1])),
                            ("width", Value::Int(WIDTH)),
                            ("height", Value::Int(HEIGHT)),
                        ],
                        children: vec![Node {
                            name: "entities",
                            attributes: vec![],
                            children: entities,
                        }],
                    }],
                }],
            },
        }
    }

    fn step(run: &mut RoomRun, map: &Map<'_>, input: u8, dash: bool) -> LifecycleEvent {
        run.step_with_dash_lifecycle(
            map,
            RoomInput::from_code(input).unwrap(),
            GripInput::default(),
            dash,
        )
        .unwrap()
        .1
    }

    #[test]
    fn single_use_refill_stays_consumed_until_fresh_room_mount() {
        for (name, [x, y]) in [
            ("fixture-negative", [-96, -128]),
            ("fixture-positive", [312, 72]),
        ] {
            let expected = [[
                i64::from(x + 49),
                i64::from(y + 203),
                i64::from(x + 59),
                i64::from(y + 213),
            ]];
            for (one_use, config) in [(true, Some(Value::Bool(true))), (false, None)] {
                let map = fixture(name, [x, y], Some(config));
                let mut run = RoomRun::load(&map, "lvl_invented", actor(x + 44, y + 216)).unwrap();
                run.enable_ordinary_dash();
                run.enable_dash_refills(&map).unwrap();
                run.enable_spike_respawn(&map).unwrap();
                assert_eq!(
                    run.dash_refill_markers().collect::<Vec<_>>(),
                    expected,
                    "{name}, oneUse={one_use}"
                );
                assert_eq!(step(&mut run, &map, b'2', false), LifecycleEvent::Active);
                assert_eq!(
                    run.dash_refill_markers().count(),
                    1,
                    "full charge must not consume pickup"
                );
                for age in 0..15 {
                    assert_eq!(step(&mut run, &map, b'2', age == 0), LifecycleEvent::Active);
                }
                assert_eq!(
                    run.dash_refill_markers().count(),
                    0,
                    "ordinary dash must collect pickup"
                );
                for age in 0..5 {
                    assert_eq!(step(&mut run, &map, b'2', age == 0), LifecycleEvent::Active);
                }
                assert_eq!(
                    run.actor.horizontal_speed, 240.0,
                    "pickup funded a fresh second air dash"
                );
                for _ in 0..160 {
                    run.actor = actor(x + 512, y + 216);
                    assert_eq!(step(&mut run, &map, b'0', false), LifecycleEvent::Active);
                }
                assert_eq!(run.dash_refill_markers().count(), usize::from(!one_use));
                run.actor = actor(x + 514, y + 512);
                assert_eq!(step(&mut run, &map, b'0', false), LifecycleEvent::Died);
                let mut spawned = false;
                for _ in 0..100 {
                    if step(&mut run, &map, b'0', false) == LifecycleEvent::Spawned {
                        spawned = true;
                        break;
                    }
                }
                assert!(spawned);
                assert_eq!(run.actor.horizontal.position(), x + 44);
                assert_eq!(run.actor.vertical.axis.position(), y + 216);
                assert_eq!(run.dash_refill_markers().collect::<Vec<_>>(), expected);
            }
            let missing = fixture(name, [x, y], None);
            let mut run = RoomRun::load(&missing, "lvl_invented", actor(x + 44, y + 216)).unwrap();
            run.enable_ordinary_dash();
            run.enable_dash_refills(&missing).unwrap();
            assert_eq!(run.dash_refill_markers().count(), 0);
            let mistyped = fixture(name, [x, y], Some(Some(Value::Text("true".into()))));
            assert!(run.enable_dash_refills(&mistyped).is_err());
            assert_eq!(run.dash_refill_markers().count(), 0);
        }
    }
}
