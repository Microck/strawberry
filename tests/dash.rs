use strawberry_parity::{
    dash::{DashAim, DashTick, OrdinaryDash, VerticalAim},
    locomotion::{CollisionProbe, NormalLocomotion},
    movement::{Direction, PixelAxis},
    vertical::NormalVertical,
};

const UP: DashAim = DashAim {
    horizontal: Direction::Neutral,
    vertical: VerticalAim::Up,
};
const DIAGONAL: DashAim = DashAim {
    horizontal: Direction::Right,
    vertical: VerticalAim::Up,
};
const NEUTRAL: DashAim = DashAim {
    horizontal: Direction::Neutral,
    vertical: VerticalAim::Neutral,
};

fn actor(x: i32) -> NormalLocomotion {
    NormalLocomotion {
        horizontal: PixelAxis::new(x),
        horizontal_speed: 0.0,
        vertical: NormalVertical::new(PixelAxis::new(0), 0.0),
    }
}

fn clear(_: CollisionProbe, _: i32, _: i32) -> bool {
    false
}

#[test]
fn freezes_then_samples_aim_once_and_carries_diagonal_exit_motion() {
    let mut actor = actor(0);
    let mut dash = OrdinaryDash::start(&mut actor, Direction::Right);
    let stationary = actor;
    for phase in [DashTick::Freeze(2), DashTick::Freeze(1), DashTick::Windup] {
        assert_eq!(dash.step(&mut actor, UP, clear), Some(phase));
        assert_eq!(actor, stationary);
    }

    assert_eq!(
        dash.step(&mut actor, DIAGONAL, clear),
        Some(DashTick::Burst)
    );
    assert_eq!(
        (actor.horizontal.position(), actor.vertical.axis.position()),
        (3, -3)
    );
    for _ in 0..9 {
        assert_eq!(dash.step(&mut actor, NEUTRAL, clear), Some(DashTick::Burst));
    }
    assert_eq!(
        (actor.horizontal.position(), actor.vertical.axis.position()),
        (28, -28)
    );
    assert_eq!(actor.horizontal_speed, 169.705_63);
    assert_eq!(actor.vertical.speed, -169.705_63);
    assert_eq!(dash.step(&mut actor, UP, clear), Some(DashTick::Exit));
    assert_eq!(
        (actor.horizontal.position(), actor.vertical.axis.position()),
        (30, -30)
    );
    assert_eq!(actor.horizontal_speed, 113.137_085);
    assert_eq!(actor.vertical.speed, -84.852_81);
    assert_eq!(dash.step(&mut actor, NEUTRAL, clear), None);
}

#[test]
fn released_aim_uses_facing_and_held_up_has_no_horizontal_drift() {
    for (launch, position, speed) in [
        (NEUTRAL, [-43, 0], [-160.0, 0.0]),
        (UP, [0, -42], [0.0, -120.0]),
    ] {
        let mut actor = actor(0);
        let mut dash = OrdinaryDash::start(&mut actor, Direction::Left);
        for _ in 0..3 {
            dash.step(&mut actor, DIAGONAL, clear).unwrap();
        }
        for _ in 0..11 {
            dash.step(&mut actor, launch, clear).unwrap();
        }
        assert_eq!(
            [actor.horizontal.position(), actor.vertical.axis.position()],
            position
        );
        assert_eq!([actor.horizontal_speed, actor.vertical.speed], speed);
    }
}

#[test]
fn stops_at_the_wall_and_a_failed_step_can_be_retried() {
    let mut at_wall = actor(0);
    let mut overflowing = actor(i32::MAX);
    let mut dash = OrdinaryDash::start(&mut at_wall, Direction::Right);
    let mut failing = OrdinaryDash::start(&mut overflowing, Direction::Right);
    for _ in 0..3 {
        dash.step(&mut at_wall, NEUTRAL, clear).unwrap();
        failing.step(&mut overflowing, NEUTRAL, clear).unwrap();
    }
    let before = overflowing;
    assert_eq!(failing.step(&mut overflowing, NEUTRAL, clear), None);
    assert_eq!(overflowing, before);
    assert_eq!(
        failing.step(&mut overflowing, UP, clear),
        Some(DashTick::Burst)
    );

    assert_eq!(
        dash.step(&mut at_wall, NEUTRAL, |probe, x, _| probe
            == CollisionProbe::Horizontal
            && x == 2),
        Some(DashTick::Contact {
            horizontal: true,
            vertical: false
        })
    );
    assert_eq!(at_wall.horizontal.position(), 1);
    assert_eq!(at_wall.horizontal_speed, 0.0);
    assert_eq!(dash.step(&mut at_wall, UP, clear), None);
}

fn temple_b09_upper_and_lower_fixture() -> strawberry_parity::map::Map<'static> {
    use strawberry_parity::map::{Map, Node, Value};
    let room = Node {
        name: "level",
        attributes: vec![
            ("name", Value::Text("lvl_b-09".into())),
            ("x", Value::Int(4160)),
            ("y", Value::Int(-824)),
            ("width", Value::Int(320)),
            ("height", Value::Int(184)),
        ],
        children: vec![
            Node {
                name: "solids",
                attributes: vec![(
                    "innerText",
                    Value::Text(
                        (0..23)
                            .map(|row| match row {
                                4 => format!("1111{}", "0".repeat(36)),
                                20 => format!("{}11{}", "0".repeat(22), "0".repeat(16)),
                                22 => "1".repeat(40),
                                _ => "0".repeat(40),
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                            .into(),
                    ),
                )],
                children: vec![],
            },
            Node {
                name: "entities",
                attributes: vec![],
                children: [(48, 40), (288, 128), (280, 85)]
                    .into_iter()
                    .map(|(x, y)| Node {
                        name: "booster",
                        attributes: vec![
                            ("x", Value::Int(x)),
                            ("y", Value::Int(y)),
                            ("red", Value::Bool(true)),
                        ],
                        children: vec![],
                    })
                    .collect(),
            },
        ],
    };
    Map {
        name: "5-MirrorTemple",
        root: Node {
            name: "Map",
            attributes: vec![],
            children: vec![Node {
                name: "levels",
                attributes: vec![],
                children: vec![room],
            }],
        },
    }
}

#[test]
fn temple_b09_upper_booster_remains_independent_of_lower() {
    use strawberry_parity::room_run::{DashButtons, GripInput, LifecycleEvent, RoomInput, RoomRun};
    let map = temple_b09_upper_and_lower_fixture();
    let mark = [4200, -792, 4216, -776];
    for (lead, expected) in [(15, false), (18, false), (40, true)] {
        let mut start = actor(4168);
        start.vertical = NormalVertical::new(PixelAxis::new(-792), 0.0);
        let mut run = RoomRun::load(&map, "lvl_b-09", start).unwrap();
        run.enable_ordinary_dash();
        assert!(run
            .red_booster_markers()
            .eq([mark, [4440, -704, 4456, -688]]));
        let mut caught = false;
        let mut launched = false;
        for update in 0..64 {
            let (_, life) = run
                .step_with_dash_buttons_lifecycle(
                    &map,
                    RoomInput {
                        direction: if update < lead || expected {
                            Direction::Right
                        } else {
                            Direction::Neutral
                        },
                        jump_held: false,
                    },
                    GripInput::default(),
                    DashButtons::default(),
                )
                .unwrap();
            assert_eq!(life, LifecycleEvent::Active);
            caught |= !run.red_booster_markers().any(|marker| marker == mark);
            launched |= caught
                && run.actor.horizontal_speed == 240.0
                && run.actor.vertical.axis.position() == -777;
        }
        assert_eq!(
            (caught, launched),
            (expected, expected),
            "right lead {lead}"
        );
    }
}

#[test]
fn temple_b09_measured_downward_cancel_lands_on_the_lower_pillar() {
    use strawberry_parity::{
        climb::ClimbMotion,
        room_run::{DashButtons, DashInput, GripInput, LifecycleEvent, RoomInput, RoomRun},
    };
    let map = temple_b09_upper_and_lower_fixture();
    for (lead, landing) in [
        (75, None),
        (78, Some(4336)),
        (79, Some(4340)),
        (80, Some(4344)),
        (81, Some(4348)),
        (82, Some(4352)),
        (83, None),
    ] {
        let mut start = actor(4168);
        start.vertical = NormalVertical::new(PixelAxis::new(-792), 0.0);
        let mut run = RoomRun::load(&map, "lvl_b-09", start).unwrap();
        run.enable_ordinary_dash();
        let mut down_dash = false;
        let tail = if landing.is_some() { 76 } else { 6 };
        for update in 0..lead + tail {
            let wants_down = (lead..lead + 8).contains(&update);
            let (_, life) = run
                .step_with_dash_buttons_lifecycle(
                    &map,
                    RoomInput {
                        direction: if update < lead {
                            Direction::Right
                        } else {
                            Direction::Neutral
                        },
                        jump_held: false,
                    },
                    GripInput {
                        held: false,
                        motion: if wants_down {
                            ClimbMotion::Down
                        } else {
                            ClimbMotion::Hold
                        },
                    },
                    DashButtons {
                        ordinary: DashInput {
                            pressed: update == lead,
                            held: wants_down,
                        },
                        crouch: DashInput::default(),
                    },
                )
                .unwrap();
            assert_eq!(life, LifecycleEvent::Active);
            down_dash |= run.actor.vertical.speed == 240.0;
        }
        assert_eq!(down_dash, landing.is_some(), "right lead {lead}");
        if let Some(x) = landing {
            assert_eq!(
                (
                    run.actor.horizontal.position(),
                    run.actor.vertical.axis.position()
                ),
                (x, -664),
                "right lead {lead}"
            );
            assert_eq!(
                (run.actor.horizontal_speed, run.actor.vertical.speed),
                (0.0, 0.0)
            );
        }
    }
}

#[test]
fn temple_b09_lower_pillar_accepts_horizontal_dash_jump_after_leaving_support() {
    use strawberry_parity::room_run::{DashButtons, DashInput, GripInput, RoomInput, RoomRun};
    let map = temple_b09_upper_and_lower_fixture();
    for (direction, sign) in [(Direction::Left, -1), (Direction::Right, 1)] {
        for (lead, accepted) in [(7, true), (8, true), (9, true), (13, false)] {
            let mut start = actor(4344);
            start.vertical = NormalVertical::new(PixelAxis::new(-664), 0.0);
            let mut run = RoomRun::load(&map, "lvl_b-09", start).unwrap();
            run.enable_ordinary_dash();
            for frame in 0..=lead + 1 {
                let (row, _) = run
                    .step_with_dash_buttons_lifecycle(
                        &map,
                        RoomInput {
                            direction,
                            jump_held: frame == lead + 1,
                        },
                        GripInput::default(),
                        DashButtons {
                            ordinary: DashInput {
                                pressed: frame == 0,
                                held: frame == 0,
                            },
                            crouch: DashInput::default(),
                        },
                    )
                    .unwrap();
                assert_eq!(
                    row.motion.jumped,
                    accepted && frame == lead + 1,
                    "{direction:?}/{lead}/{frame}"
                );
                if accepted && frame == lead + 1 {
                    assert!(!row.motion.before_move_grounded, "{direction:?}/{lead}");
                    assert_eq!(run.actor.horizontal_speed, sign as f32 * 260.0);
                    assert_eq!(run.actor.vertical.speed, -105.0);
                    assert_eq!(
                        run.actor.horizontal.position(),
                        4344 + sign * (4 * (lead - 3) + 4)
                    );
                    assert_eq!(run.actor.vertical.axis.position(), -666);
                }
            }
        }
    }
}

#[test]
fn temple_b09_lower_pillar_hyper_retains_the_measured_upward_dash() {
    use strawberry_parity::{
        climb::ClimbMotion,
        room_run::{DashButtons, DashInput, GripInput, RoomInput, RoomRun},
    };
    let map = temple_b09_upper_and_lower_fixture();
    for (second_press, accepted) in [(14, false), (15, true), (30, true)] {
        let mut start = actor(4334);
        start.vertical = NormalVertical::new(PixelAxis::new(-664), 0.0);
        let mut run = RoomRun::load(&map, "lvl_b-09", start).unwrap();
        run.enable_ordinary_dash();
        let mut caught = false;
        for frame in 0..=second_press + 7 {
            let pressing_dash = frame == 0 || frame == second_press;
            let (row, _) = run
                .step_with_dash_buttons_lifecycle(
                    &map,
                    RoomInput {
                        direction: if frame < second_press {
                            Direction::Right
                        } else {
                            Direction::Neutral
                        },
                        jump_held: (10..17).contains(&frame),
                    },
                    GripInput {
                        held: false,
                        motion: if frame < 10 {
                            ClimbMotion::Down
                        } else if frame >= second_press {
                            ClimbMotion::Up
                        } else {
                            ClimbMotion::Hold
                        },
                    },
                    DashButtons {
                        ordinary: DashInput {
                            pressed: pressing_dash,
                            held: pressing_dash,
                        },
                        crouch: DashInput::default(),
                    },
                )
                .unwrap();
            if frame == 10 {
                assert!(row.motion.jumped && row.motion.before_move_grounded);
                assert_eq!(
                    (run.actor.horizontal_speed, run.actor.vertical.speed),
                    (325.0, -52.5)
                );
            }
            caught |= run.actor.vertical.speed == -240.0;
        }
        assert_eq!(caught, accepted, "second dash at {second_press}");
    }
}

#[test]
fn temple_b09_closed_gate_rim_clips_then_restores_the_short_jump_speed() {
    use strawberry_parity::{
        climb::ClimbMotion,
        map::{Node, Value},
        room_run::{DashButtons, DashInput, GripInput, RoomInput, RoomRun},
    };
    for added_gate in [false, true] {
        let mut map = temple_b09_upper_and_lower_fixture();
        if added_gate {
            let room = &mut map.root.children[0].children[0];
            let entities = room
                .children
                .iter_mut()
                .find(|node| node.name == "entities")
                .unwrap();
            entities.children.push(Node {
                name: "templeGate",
                attributes: vec![
                    ("x", Value::Int(264)),
                    ("y", Value::Int(104)),
                    ("height", Value::Int(40)),
                    ("type", Value::Text("NearestSwitch".into())),
                ],
                children: vec![],
            });
        }
        let mut start = actor(4334);
        start.horizontal = PixelAxis::from_snapshot(4334, -0.5).unwrap();
        start.vertical = NormalVertical::new(PixelAxis::new(-664), 0.0);
        let mut run = RoomRun::load(&map, "lvl_b-09", start).unwrap();
        run.enable_ordinary_dash();
        assert_eq!(
            run.temple_passage_markers().next(),
            added_gate.then_some([4424, -720, 4432, -680])
        );
        for frame in 0..=29 {
            let (row, _) = run
                .step_with_dash_buttons_lifecycle(
                    &map,
                    RoomInput {
                        direction: Direction::Right,
                        jump_held: (10..17).contains(&frame),
                    },
                    GripInput {
                        held: false,
                        motion: if frame < 10 {
                            ClimbMotion::Down
                        } else {
                            ClimbMotion::Hold
                        },
                    },
                    DashButtons {
                        ordinary: DashInput {
                            pressed: frame == 0,
                            held: frame == 0,
                        },
                        crouch: DashInput::default(),
                    },
                )
                .unwrap();
            let a = run.actor;
            let x = a.horizontal.position() as f32 + a.horizontal.remainder();
            let y = a.vertical.axis.position() as f32 + a.vertical.axis.remainder();
            match frame {
                23 => {
                    let expected_x = if added_gate { 4420.0 } else { 4423.126 };
                    assert!((x - expected_x).abs() < 0.002, "{x}");
                    assert_eq!(row.motion.blocked_x, added_gate);
                    assert_eq!(y, -669.25);
                }
                24 => {
                    let expected_x = if added_gate { 4424.406 } else { 4427.532 };
                    assert!((x - expected_x).abs() < 0.002, "{x}");
                    assert!((a.horizontal_speed - 264.333).abs() < 0.002);
                }
                29 => {
                    let expected_x = if added_gate { 4_445.35 } else { 4448.476 };
                    assert!((x - expected_x).abs() < 0.002, "{x}");
                    assert!((y + 658.75).abs() < 0.002);
                }
                _ => {}
            }
        }
    }
}

#[test]
fn temple_b09_lower_booster_captures_upward_dash_and_launches_straight_up() {
    use strawberry_parity::{
        climb::ClimbMotion,
        room_run::{DashButtons, DashInput, GripInput, LifecycleEvent, RoomInput, RoomRun},
    };
    let map = temple_b09_upper_and_lower_fixture();
    let lower = [4440, -704, 4456, -688];
    for (x, expected) in [(4432, false), (4445, true), (4448, true), (4464, false)] {
        let mut start = actor(x);
        start.vertical = NormalVertical::new(PixelAxis::new(-659), 142.5);
        let mut run = RoomRun::load(&map, "lvl_b-09", start).unwrap();
        run.enable_ordinary_dash();
        let mut caught = false;
        let mut launched = false;
        for update in 0..=37 {
            let (_, life) = run
                .step_with_dash_buttons_lifecycle(
                    &map,
                    RoomInput {
                        direction: Direction::Neutral,
                        jump_held: false,
                    },
                    GripInput {
                        held: false,
                        motion: ClimbMotion::Up,
                    },
                    DashButtons {
                        ordinary: DashInput {
                            pressed: update == 0,
                            held: update == 0,
                        },
                        crouch: DashInput::default(),
                    },
                )
                .unwrap();
            assert_eq!(life, LifecycleEvent::Active);
            caught |= !run.red_booster_markers().any(|marker| marker == lower);
            launched |= caught
                && run.actor.horizontal.position() == 4448
                && run.actor.vertical.axis.position() == -693
                && run.actor.horizontal_speed == 0.0
                && run.actor.vertical.speed == -240.0;
        }
        assert_eq!((caught, launched), (expected, expected), "{x}");
    }
}

#[test]
fn temple_b09_red_flight_presses_ceiling_switch_and_delays_gate_opening() {
    use strawberry_parity::{
        climb::ClimbMotion,
        map::{Node, Value},
        room_run::{DashButtons, DashInput, GripInput, LifecycleEvent, RoomInput, RoomRun},
    };
    let mut map = temple_b09_upper_and_lower_fixture();
    let room = &mut map.root.children[0].children[0];
    let solids = room
        .children
        .iter_mut()
        .find(|node| node.name == "solids")
        .unwrap();
    let Value::Text(tiles) = &mut solids.attributes[0].1 else {
        unreachable!()
    };
    let mut rows: Vec<_> = tiles.lines().map(str::to_owned).collect();
    rows[1] = format!("{}11{}", "0".repeat(35), "0".repeat(3));
    *tiles = rows.join("\n").into();
    let entities = room
        .children
        .iter_mut()
        .find(|node| node.name == "entities")
        .unwrap();
    entities.children.extend([
        Node {
            name: "templeGate",
            attributes: vec![
                ("x", Value::Int(264)),
                ("y", Value::Int(104)),
                ("height", Value::Int(40)),
                ("type", Value::Text("NearestSwitch".into())),
            ],
            children: vec![],
        },
        Node {
            name: "dashSwitchV",
            attributes: vec![
                ("x", Value::Int(280)),
                ("y", Value::Int(16)),
                ("ceiling", Value::Bool(true)),
                ("persistent", Value::Bool(false)),
            ],
            children: vec![],
        },
    ]);
    let mut start = actor(4445);
    start.vertical = NormalVertical::new(PixelAxis::new(-659), 142.5);
    let mut run = RoomRun::load(&map, "lvl_b-09", start).unwrap();
    run.enable_ordinary_dash();
    let gate = [4424, -720, 4432, -680];
    let switch = [4440, -808, 4456, -800];
    assert!(run.temple_passage_markers().eq([gate, switch]));
    let mut pressed = None;
    let mut opened = false;
    for frame in 0..100 {
        let (_, life) = run
            .step_with_dash_buttons_lifecycle(
                &map,
                RoomInput {
                    direction: Direction::Neutral,
                    jump_held: false,
                },
                GripInput {
                    held: false,
                    motion: ClimbMotion::Up,
                },
                DashButtons {
                    ordinary: DashInput {
                        pressed: frame == 0,
                        held: frame == 0,
                    },
                    crouch: DashInput::default(),
                },
            )
            .unwrap();
        assert_eq!(life, LifecycleEvent::Active);
        if pressed.is_none() && !run.temple_passage_markers().any(|m| m == switch) {
            pressed = Some(frame);
            assert_eq!(run.actor.vertical.axis.position(), -789);
            assert_eq!(run.actor.vertical.speed, -240.0);
        }
        let age = pressed.map(|press| frame - press);
        if age == Some(3) {
            assert_eq!(run.actor.vertical.axis.position(), -797);
            assert_eq!(run.actor.vertical.speed, 0.0);
        }
        if age == Some(23) {
            assert!(run.temple_passage_markers().next().is_none());
            opened = true;
            break;
        }
        assert!(run.temple_passage_markers().any(|m| m == gate));
    }
    assert!(opened);
    let reload = RoomRun::load(&map, "lvl_b-09", start).unwrap();
    assert!(reload.temple_passage_markers().eq([gate, switch]));
}

#[test]
fn temple_b19_measured_rims_stop_grip_but_allow_neutral_climb_jump() {
    use strawberry_parity::{
        climb::ClimbMotion,
        map::{Map, Node, Value},
        room_run::{GripInput, RoomInput, RoomRun},
    };
    for (chapter, entity, entity_x, tile, matched, remainder) in [
        ("5-MirrorTemple", "spikesUp", 360, 45, true, 0.25),
        ("5-MirrorTemple", "spikesUp", 368, 45, false, 0.25),
        ("unrelated", "spikesUp", 360, 45, false, 0.25),
        ("5-MirrorTemple", "spinner", 744, 92, true, 0.25),
        ("5-MirrorTemple", "spinner", 752, 92, false, 0.25),
        ("unrelated", "spinner", 744, 92, false, 0.25),
        ("5-MirrorTemple", "spikesUp", 912, 114, true, 0.103_1),
        ("5-MirrorTemple", "spikesUp", 920, 114, false, 0.103_1),
        ("5-MirrorTemple", "spikesUp", 1144, 143, true, 0.25),
        ("5-MirrorTemple", "spikesUp", 1152, 143, false, 0.25),
        ("5-MirrorTemple", "spikesUp", 1304, 163, true, 0.25),
        ("5-MirrorTemple", "spikesUp", 1312, 163, false, 0.25),
    ] {
        let start_x = 5248 + tile as i32 * 8 - 4;
        let width = tile + 13;
        let booster_x = match tile {
            114 => Some(936),
            143 => Some(1208),
            163 => Some(1368),
            _ => None,
        };
        let map = Map {
            name: chapter,
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: vec![Node {
                        name: "level",
                        attributes: vec![
                            ("name", Value::Text("lvl_b-19".into())),
                            ("x", Value::Int(5248)),
                            ("y", Value::Int(-376)),
                            ("width", Value::Int(width as i32 * 8)),
                            ("height", Value::Int(160)),
                        ],
                        children: vec![
                            Node {
                                name: "solids",
                                attributes: vec![(
                                    "innerText",
                                    Value::Text(
                                        (0..20)
                                            .map(|row| match row {
                                                10..=15 => format!("{}100", "0".repeat(tile)),
                                                _ => "0".repeat(width),
                                            })
                                            .collect::<Vec<_>>()
                                            .join("\n")
                                            .into(),
                                    ),
                                )],
                                children: vec![],
                            },
                            Node {
                                name: "entities",
                                attributes: vec![],
                                children: [
                                    Node {
                                        name: entity,
                                        attributes: vec![
                                            ("x", Value::Int(entity_x)),
                                            ("y", Value::Int(80)),
                                            ("width", Value::Int(8)),
                                        ],
                                        children: vec![],
                                    },
                                    Node {
                                        name: "booster",
                                        attributes: vec![
                                            ("x", Value::Int(booster_x.unwrap_or_default())),
                                            ("y", Value::Int(96)),
                                            ("red", Value::Bool(true)),
                                        ],
                                        children: vec![],
                                    },
                                    Node {
                                        name: "booster",
                                        attributes: vec![
                                            ("x", Value::Int(booster_x.unwrap_or_default() + 24)),
                                            ("y", Value::Int(96)),
                                            ("red", Value::Bool(true)),
                                        ],
                                        children: vec![],
                                    },
                                ]
                                .into_iter()
                                .take(if booster_x.is_some() { 3 } else { 1 })
                                .collect(),
                            },
                        ],
                    }],
                }],
            },
        };
        let mut start = actor(start_x);
        start.vertical = NormalVertical::new(PixelAxis::new(-273), 0.0);
        let mut run = RoomRun::load(&map, "lvl_b-19", start).unwrap();
        run.enable_ordinary_dash();
        if let Some(booster) = booster_x {
            let world_x = 5248 + i64::from(booster);
            assert!(run
                .red_booster_markers()
                .eq([[world_x - 8, -288, world_x + 8, -272]]));
        }
        for _ in 0..40 {
            run.step_with_dash(
                RoomInput {
                    direction: Direction::Right,
                    jump_held: false,
                },
                GripInput {
                    held: true,
                    motion: ClimbMotion::Up,
                },
                false,
            )
            .unwrap();
        }
        if !matched {
            assert_ne!(
                run.actor.vertical.axis,
                PixelAxis::from_snapshot(-289, remainder).unwrap()
            );
            continue;
        }
        assert_eq!(run.actor.horizontal.position(), start_x);
        assert_eq!(
            run.actor.vertical.axis,
            PixelAxis::from_snapshot(-289, remainder).unwrap()
        );
        assert_eq!(run.actor.vertical.speed, 0.0);

        let tick = run
            .step_with_dash(
                RoomInput {
                    direction: Direction::Neutral,
                    jump_held: true,
                },
                GripInput {
                    held: true,
                    motion: ClimbMotion::Hold,
                },
                false,
            )
            .unwrap();
        assert!(tick.motion.jumped);
        for _ in 0..10 {
            run.step_with_dash(
                RoomInput {
                    direction: Direction::Neutral,
                    jump_held: true,
                },
                GripInput::default(),
                false,
            )
            .unwrap();
        }
        assert!(run.actor.vertical.axis.position() < -299);
        let before_dash = run.actor;
        run.step_with_dash(
            RoomInput {
                direction: Direction::Right,
                jump_held: false,
            },
            GripInput::default(),
            true,
        )
        .unwrap();
        assert_eq!(run.actor.horizontal, before_dash.horizontal);
        assert_eq!(run.actor.vertical.axis, before_dash.vertical.axis);
        assert_eq!(run.actor.vertical.speed, 0.0);
        for _ in 0..5 {
            run.step_with_dash(
                RoomInput {
                    direction: Direction::Right,
                    jump_held: false,
                },
                GripInput::default(),
                false,
            )
            .unwrap();
        }
        assert!(run.actor.horizontal.position() > start_x + 4);
        assert_eq!(run.actor.horizontal_speed, 240.0);
    }
}

#[test]
fn temple_b19_hanger_grab_corrects_two_pixels_and_preserves_fractional_motion() {
    use strawberry_parity::{
        map::{Map, Node, Value},
        room_run::{GripInput, RoomInput, RoomRun},
    };
    for (chapter, column, feet, held, grabs) in [
        ("5-MirrorTemple", 108, -236, true, true),
        ("5-MirrorTemple", 108, -236, false, false),
        ("5-MirrorTemple", 108, -235, true, false),
        ("5-MirrorTemple", 109, -236, true, false),
        ("unrelated", 108, -236, true, false),
    ] {
        let map = Map {
            name: chapter,
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: vec![Node {
                        name: "level",
                        attributes: vec![
                            ("name", Value::Text("lvl_b-19".into())),
                            ("x", Value::Int(5248)),
                            ("y", Value::Int(-376)),
                            ("width", Value::Int(896)),
                            ("height", Value::Int(184)),
                        ],
                        children: vec![Node {
                            name: "solids",
                            attributes: vec![(
                                "innerText",
                                Value::Text(
                                    (0..23)
                                        .map(|row| match row {
                                            2..=15 => format!(
                                                "{}11{}",
                                                "0".repeat(column),
                                                "0".repeat(110 - column)
                                            ),
                                            _ => "0".repeat(112),
                                        })
                                        .collect::<Vec<_>>()
                                        .join("\n")
                                        .into(),
                                ),
                            )],
                            children: vec![],
                        }],
                    }],
                }],
            },
        };
        let mut start = actor(6108);
        start.horizontal = PixelAxis::from_snapshot(6108, -0.485).unwrap();
        start.horizontal_speed = 90.0;
        start.vertical =
            NormalVertical::new(PixelAxis::from_snapshot(feet, -0.355).unwrap(), 160.0);
        let mut run = RoomRun::load(&map, "lvl_b-19", start).unwrap();
        run.enable_ordinary_dash();
        let input = RoomInput {
            direction: Direction::Right,
            jump_held: false,
        };
        let grip = GripInput {
            held,
            ..GripInput::default()
        };
        run.step_with_dash(input, grip, false).unwrap();
        if grabs {
            assert_eq!(run.actor.horizontal, start.horizontal);
            assert_eq!(run.actor.horizontal_speed, 0.0);
            assert_eq!(run.actor.vertical.axis.position(), -238);
            assert!((run.actor.vertical.axis.remainder() - 0.178_33).abs() < 0.000_1);
            assert_eq!(run.actor.vertical.speed, 32.0);
            let attached = run.actor.vertical.axis;
            run.step_with_dash(input, grip, false).unwrap();
            assert_eq!(run.actor.vertical.axis, attached);
            assert_eq!(run.actor.vertical.speed, 0.0);
        } else {
            assert_eq!(run.actor.horizontal_speed, 90.0);
            assert_eq!(run.actor.vertical.speed, 160.0);
            assert_ne!(run.actor.horizontal, start.horizontal);
        }
    }
}
