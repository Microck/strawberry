use strawberry_parity::{
    map::{Node, Value},
    zip_mover::{ZipMotor, ZipTrack},
};

fn track() -> ZipTrack {
    ZipTrack {
        start: [-10, 4],
        end: [90, -16],
        size: [8, 24],
    }
}

#[test]
fn waits_for_a_rider_then_finishes_even_if_the_rider_leaves() {
    let path = track();
    let mut mover = ZipMotor::new(path);
    for _ in 0..100 {
        mover.step(false);
        assert_eq!(mover.position(), [-10.0, 4.0]);
    }
    mover.step(true);
    for _ in 0..6 {
        mover.step(false);
        assert_eq!(mover.position(), [-10.0, 4.0]);
    }
    mover.step(false);
    assert!(mover.position()[0] > -10.0);
    for _ in 0..29 {
        mover.step(false);
    }
    assert_eq!(mover.position(), [90.0, -16.0]);
    for _ in 0..31 {
        mover.step(false);
        assert_eq!(mover.position(), [90.0, -16.0]);
    }
    mover.step(false);
    assert!(mover.position()[0] < 90.0);
    for _ in 0..119 {
        mover.step(false);
    }
    assert_eq!(mover.position(), [-10.0, 4.0]);

    // A rider standing at home will trigger another complete trip.
    for _ in 0..38 {
        mover.step(true);
        assert_eq!(mover.position(), [-10.0, 4.0]);
    }
    mover.step(true);
    assert!(mover.position()[0] > -10.0);
}

#[test]
fn reads_room_local_dimensions_and_rejects_multiple_targets() {
    let target = || Node {
        name: "node",
        attributes: vec![("x", Value::Short(90)), ("y", Value::Short(-16))],
        children: vec![],
    };
    let mut room = Node {
        name: "level",
        attributes: vec![("x", Value::Int(1234))],
        children: vec![Node {
            name: "entities",
            attributes: vec![],
            children: vec![Node {
                name: "zipMover",
                attributes: vec![
                    ("x", Value::Short(-10)),
                    ("y", Value::Byte(4)),
                    ("width", Value::Byte(8)),
                    ("height", Value::Byte(24)),
                ],
                children: vec![target()],
            }],
        }],
    };
    assert_eq!(ZipTrack::from_room(&room).unwrap(), vec![track()]);
    room.children[0].children[0].children.push(target());
    assert!(ZipTrack::from_room(&room).is_err());
}

#[test]
fn city_late_zip_carries_only_the_verified_right_grab() {
    use strawberry_parity::{
        climb::ClimbMotion,
        locomotion::NormalLocomotion,
        map::Map,
        movement::{Direction, PixelAxis},
        room_run::{GripInput, RoomInput, RoomRun},
        vertical::NormalVertical,
    };
    let checkpoint = |x, y| NormalLocomotion {
        horizontal: PixelAxis::new(x),
        horizontal_speed: 0.,
        vertical: NormalVertical::new(PixelAxis::new(y), 0.),
    };

    for (map_name, room_name, end_x, from_x, grab, spikes, must_move) in [
        ("1-ForsakenCity", "lvl_9b", 80, 46, true, 1, true),
        ("1-ForsakenCity", "lvl_9b", 80, 46, false, 1, false),
        ("1-ForsakenCity", "lvl_9b", 81, 46, true, 1, false),
        ("1-ForsakenCity", "lvl_other", 80, 46, true, 1, false),
        ("unrelated", "lvl_9b", 80, 46, true, 1, false),
        ("1-ForsakenCity", "lvl_9b", 80, 105, true, 1, false),
        ("1-ForsakenCity", "lvl_9b", 80, 46, true, 0, false),
        ("1-ForsakenCity", "lvl_9b", 80, 46, true, 2, false),
    ] {
        let mut level = Node {
            name: "level",
            attributes: vec![
                ("name", Value::Text(room_name.into())),
                ("x", Value::Int(0)),
                ("y", Value::Int(0)),
                ("width", Value::Int(128)),
                ("height", Value::Int(144)),
            ],
            children: vec![Node {
                name: "solids",
                attributes: vec![(
                    "innerText",
                    Value::Text(("0000000000000000\n".repeat(13) + "1111111111111111\n").into()),
                )],
                children: vec![],
            }],
        };
        level.children.push(Node {
            name: "entities",
            attributes: vec![],
            children: vec![Node {
                name: "zipMover",
                attributes: vec![
                    ("x", Value::Int(16)),
                    ("y", Value::Int(72)),
                    ("width", Value::Int(24)),
                    ("height", Value::Int(32)),
                ],
                children: vec![Node {
                    name: "node",
                    attributes: vec![("x", Value::Int(end_x)), ("y", Value::Int(72))],
                    children: vec![],
                }],
            }],
        });
        let entities = &mut level.children.last_mut().unwrap().children;
        entities.push(Node {
            name: "player",
            attributes: vec![("x", Value::Int(from_x)), ("y", Value::Int(104))],
            children: vec![],
        });
        for _ in 0..spikes {
            entities.push(Node {
                name: "spikesUp",
                attributes: vec![
                    ("x", Value::Int(16)),
                    ("y", Value::Int(72)),
                    ("width", Value::Int(24)),
                ],
                children: vec![],
            });
        }
        let map = Map {
            name: map_name,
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
        let mut run = RoomRun::load(&map, room_name, checkpoint(from_x, 94)).unwrap();
        run.enable_ordinary_dash();
        run.enable_spike_respawn(&map).unwrap();
        run.enable_zip_movers(&map).unwrap();
        let still = run.zip_rectangles().next().unwrap();
        let mut carried = 0;
        for i in 0..96 {
            let press = i >= 64;
            let controls = RoomInput {
                direction: if press && from_x == 46 {
                    Direction::Left
                } else {
                    Direction::Neutral
                },
                jump_held: false,
            };
            let grip = if press && grab {
                GripInput {
                    held: true,
                    motion: ClimbMotion::Up,
                }
            } else {
                GripInput::default()
            };
            run.step_with_dash_lifecycle(&map, controls, grip, false)
                .unwrap();
            let zip = run.zip_rectangles().next().unwrap();
            if must_move && zip != still {
                assert_eq!(
                    run.spike_rectangles().next().unwrap(),
                    [zip[0], zip[1] - 3, zip[2], zip[1]]
                );
            }
            if zip != still && run.attached() {
                assert_eq!(i64::from(run.actor.horizontal.position()) - 4, zip[2]);
                carried += 1;
            }
        }
        let moved = run.zip_rectangles().next().unwrap() != still;
        assert_eq!(
            moved, must_move,
            "{map_name} {room_name} {end_x} {from_x} {grab}"
        );
        assert_eq!(carried > 0, must_move);
        if must_move {
            use strawberry_parity::room_run::LifecycleEvent;
            let zip = run.zip_rectangles().next().unwrap();
            let x = i32::try_from(zip[0] + 16).unwrap();
            let y = i32::try_from(zip[1] - 2).unwrap();
            run.actor = checkpoint(x, y);
            run.actor.vertical.speed = 90.;
            let idle = RoomInput::from_code(b'0').unwrap();
            let mut died = false;
            let mut spawned = false;
            for _ in 0..180 {
                let (_, phase) = run
                    .step_with_dash_lifecycle(&map, idle, GripInput::default(), false)
                    .unwrap();
                died |= phase == LifecycleEvent::Died;
                if phase == LifecycleEvent::Spawned {
                    assert!(died);
                    assert_eq!(run.zip_rectangles().next(), Some(still));
                    assert_eq!(
                        run.spike_rectangles().next(),
                        Some([still[0], still[1] - 3, still[2], still[1]])
                    );
                    spawned = true;
                    break;
                }
            }
            assert!(died && spawned);
        }
    }
}
