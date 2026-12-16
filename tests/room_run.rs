use strawberry_parity::{
    locomotion::NormalLocomotion,
    map::{Map, Node, Value},
    movement::PixelAxis,
    room_run::{RoomInput, RoomRun},
    vertical::NormalVertical,
};

fn map() -> Map<'static> {
    Map {
        name: "test",
        root: Node {
            name: "Map",
            attributes: vec![],
            children: vec![Node {
                name: "levels",
                attributes: vec![],
                children: vec![Node {
                    name: "level",
                    attributes: vec![
                        ("name", Value::Text("lvl_test".into())),
                        ("x", Value::Short(-32)),
                        ("y", Value::Byte(8)),
                        ("width", Value::Byte(32)),
                        ("height", Value::Byte(32)),
                    ],
                    children: vec![Node {
                        name: "solids",
                        attributes: vec![("innerText", Value::Text("0000\n0000\n1111".into()))],
                        children: vec![],
                    }],
                }],
            }],
        },
    }
}

fn checkpoint(x: i32, y: i32) -> NormalLocomotion {
    NormalLocomotion {
        horizontal: PixelAxis::new(x),
        horizontal_speed: 0.0,
        vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
    }
}

#[test]
fn resort_shelf_carries_a_rider_and_returns_after_a_jump() {
    use strawberry_parity::room_run::GripInput;

    let mut m = map();
    let room = &mut m.root.children[0].children[0];
    room.attributes.retain(|(k, _)| *k != "height");
    room.attributes.push(("height", Value::Int(160)));
    room.children = vec![Node {
        name: "entities",
        attributes: vec![],
        children: vec![Node {
            name: "sinkingPlatform",
            attributes: vec![
                ("x", Value::Byte(8)),
                ("y", Value::Byte(32)),
                ("width", Value::Byte(16)),
            ],
            children: vec![],
        }],
    }];
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-16, 40)).unwrap();
    run.enable_resort_locks(&m).unwrap();
    run.enable_resort_locks(&m).unwrap();
    assert_eq!(run.collision.one_way_count(), 1);
    for _ in 0..24 {
        let (row, _) = run
            .step_with_lifecycle(
                &m,
                RoomInput::from_code(b'0').unwrap(),
                GripInput::default(),
            )
            .unwrap();
        assert!(row.motion.before_move_grounded);
        assert_eq!(
            run.actor.vertical.axis.position(),
            8 + run.collision.one_way_spans().next().unwrap().2
        );
    }
    let lowered = run.collision.one_way_spans().next().unwrap().2;
    assert!(lowered > 32);
    let (row, _) = run
        .step_with_lifecycle(
            &m,
            RoomInput::from_code(b'1').unwrap(),
            GripInput::default(),
        )
        .unwrap();
    assert!(row.motion.jumped);
    for _ in 0..45 {
        run.actor = checkpoint(-31, 40);
        run.step_with_lifecycle(
            &m,
            RoomInput::from_code(b'0').unwrap(),
            GripInput::default(),
        )
        .unwrap();
    }
    assert_eq!(run.collision.one_way_spans().next().unwrap().2, 32);
}

#[test]
fn negative_origin_and_exit_keep_world_space_coordinates() {
    let m = map();
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-16, 24)).unwrap();
    let right = RoomInput::from_code(b'2').unwrap();
    let mut did_exit = false;
    for _ in 0..60 {
        let tick = run.step(right).unwrap();
        assert!(tick.motion.before_move_grounded);
        if tick.left_bounds {
            did_exit = true;
            break;
        }
    }
    assert!(did_exit);
    assert!(run.actor.horizontal.position() >= 0);
    assert!(run.step(right).is_none());
}

#[test]
fn held_jump_generates_one_press_and_invalid_checkpoints_fail() {
    let m = map();
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-20, 24)).unwrap();
    let jump = RoomInput::from_code(b'1').unwrap();
    assert!(run.step(jump).unwrap().motion.jumped);
    assert!(!run.step(jump).unwrap().motion.jumped);
    assert!(run.actor.vertical.axis.position() < 24);
    assert!(RoomRun::load(&m, "test", checkpoint(-16, 24)).is_err());
    assert!(RoomRun::load(&m, "lvl_test", checkpoint(0, 24)).is_err());
    assert!(RoomInput::from_code(b'6').is_none());
}

fn adjacent_map() -> Map<'static> {
    let mut m = map();
    m.root.children[0].children.push(Node {
        name: "level",
        attributes: vec![
            ("name", Value::Text("lvl_neighbor".into())),
            ("x", Value::Int(0)),
            ("y", Value::Byte(8)),
            ("width", Value::Byte(32)),
            ("height", Value::Byte(32)),
        ],
        children: vec![],
    });
    m
}

#[test]
fn detects_side_exit_with_ready_adjacent_room_before_center_crosses() {
    use strawberry_parity::room_run::SideExit;
    let m = adjacent_map();
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-16, 24)).unwrap();
    let right = RoomInput::from_code(b'2').unwrap();
    for _ in 0..60 {
        let row = run.step(right).unwrap();
        if row.side_exit == Some(SideExit::Right) {
            assert!(!row.left_bounds);
            assert!(run.actor.horizontal.position() < 0);
            assert!(run.enter_side_room(&m, SideExit::Left).is_err());
            let mut next = run.enter_side_room(&m, SideExit::Right).unwrap();
            assert_eq!(next.name, "lvl_neighbor");
            assert_eq!(next.actor.horizontal.position(), 4);
            assert_eq!(next.actor.horizontal.remainder(), 0.0);
            assert_eq!(
                next.actor.horizontal_speed,
                run.actor.horizontal_speed.round_ties_even()
            );
            assert!(next.step(right).is_some());
            assert!(run.step(right).is_none());
            return;
        }
    }
    panic!("expected right exit");
}

#[test]
fn side_handoff_does_not_skip_blocked_destination_tiles() {
    use strawberry_parity::room_run::SideExit;
    let mut m = adjacent_map();
    m.root.children[0].children[1].children.push(Node {
        name: "solids",
        attributes: vec![("innerText", Value::Text("1000\n1000".into()))],
        children: vec![],
    });
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-16, 24)).unwrap();
    let right = RoomInput::from_code(b'2').unwrap();
    for _ in 0..60 {
        if run.step(right).unwrap().side_exit == Some(SideExit::Right) {
            assert_eq!(
                run.enter_side_room(&m, SideExit::Right).err().unwrap().0,
                "side exit landing is obstructed"
            );
            return;
        }
    }
    panic!("expected obstructed right exit");
}

#[test]
fn grip_enters_stationary_wall_climbs_and_releases() {
    use strawberry_parity::room_run::GripInput;

    let mut m = map();
    m.root.children[0].children[0].children[0].attributes[0].1 =
        Value::Text("0001\n0001\n0001\n1111".into());
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-13, 32)).unwrap();
    let (right, up_grab) = GripInput::replay(b'6').unwrap();
    run.step_with_grip(right, up_grab).unwrap();
    assert!(run.attached());
    assert_eq!(run.actor.horizontal.position(), -12);
    for _ in 0..10 {
        run.step_with_grip(right, up_grab).unwrap();
    }
    assert!(run.attached());
    assert!(run.stamina() < 110.0);
    assert!(run.actor.vertical.axis.position() < 32);
    let stopped_y = run.actor.vertical.axis.position();
    run.step(RoomInput::from_code(b'0').unwrap()).unwrap();
    assert!(!run.attached());
    assert!(run.actor.vertical.axis.position() <= stopped_y);
}

#[test]
fn normal_airborne_jump_near_a_static_wall_moves_away() {
    let mut m = map();
    m.root.children[0].children[0].children[0].attributes[0].1 =
        Value::Text("0001\n0001\n0001\n1111".into());
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-14, 25)).unwrap();
    let tick = run.step(RoomInput::from_code(b'3').unwrap()).unwrap();
    assert!(tick.motion.jumped);
    assert_eq!(run.actor.horizontal_speed, -130.0);
    assert_eq!(run.actor.vertical.speed, -105.0);
    assert_eq!(run.actor.horizontal.position(), -16);
    run.step(RoomInput::from_code(b'3').unwrap()).unwrap();
    assert!(run.actor.horizontal_speed < -125.0);
    assert_eq!(run.actor.vertical.speed, -105.0);
}

#[test]
fn airborne_down_raises_then_releases_the_fall_limit() {
    use strawberry_parity::{climb::ClimbMotion, room_run::GripInput};

    let mut m = map();
    let level = &mut m.root.children[0].children[0];
    level.attributes[4].1 = Value::Int(1000);
    level.children.clear();
    let mut actor = checkpoint(-16, 100);
    actor.vertical.speed = 160.0;
    let mut run = RoomRun::load(&m, "lvl_test", actor).unwrap();
    let idle = RoomInput::from_code(b'0').unwrap();
    let down = GripInput {
        held: false,
        motion: ClimbMotion::Down,
    };
    run.step_with_grip(idle, down).unwrap();
    assert!(run.actor.vertical.speed > 165.0 && run.actor.vertical.speed < 165.001);
    run.step(idle).unwrap();
    assert_eq!(run.actor.vertical.speed, 160.0);
    for _ in 0..30 {
        run.step_with_grip(idle, down).unwrap();
    }
    assert_eq!(run.actor.vertical.speed, 240.0);
}

#[test]
fn crouch_slows_and_keeps_the_shorter_collider_under_a_low_ceiling() {
    use strawberry_parity::{climb::ClimbMotion, room_run::GripInput};

    let mut m = map();
    m.root.children[0].children[0].children[0].attributes[0].1 =
        Value::Text("0000\n0010\n0000\n1111".into());
    let mut actor = checkpoint(-20, 32);
    actor.horizontal_speed = 90.0;
    let mut run = RoomRun::load(&m, "lvl_test", actor).unwrap();
    let right = RoomInput::from_code(b'2').unwrap();
    let down = GripInput {
        held: false,
        motion: ClimbMotion::Down,
    };
    let first = run.step_with_grip(right, down).unwrap();
    assert!(first.motion.before_move_grounded);
    assert!(!first.motion.blocked_x);
    assert_eq!(run.actor.horizontal.position(), -19);
    assert_eq!(run.collider_height(), 6);
    let speed = run.actor.horizontal_speed;
    assert!(speed < 82.0 && speed > 81.0);
    run.step(right).unwrap();
    assert_eq!(run.collider_height(), 6, "standing overlaps the ceiling");
    assert!(run.actor.horizontal_speed < speed);
}

#[test]
fn ground_crouch_can_restore_full_height_when_open() {
    use strawberry_parity::{climb::ClimbMotion, room_run::GripInput};

    let m = map();
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-20, 24)).unwrap();
    let idle = RoomInput::from_code(b'0').unwrap();
    run.step_with_grip(
        idle,
        GripInput {
            held: false,
            motion: ClimbMotion::Down,
        },
    )
    .unwrap();
    assert_eq!(run.collider_height(), 6);
    run.step(idle).unwrap();
    assert_eq!(run.collider_height(), 11);
}

#[test]
fn wall_slide_limits_airborne_downward_motion_until_down_is_held() {
    use strawberry_parity::{climb::ClimbMotion, room_run::GripInput};

    let mut m = map();
    m.root.children[0].children[0].children[0].attributes[0].1 =
        Value::Text("0001\n0001\n0001\n1111".into());
    let mut actor = checkpoint(-12, 24);
    actor.vertical.speed = 80.0;
    let mut run = RoomRun::load(&m, "lvl_test", actor).unwrap();
    let right = RoomInput::from_code(b'2').unwrap();
    run.step(right).unwrap();
    assert!(run.actor.vertical.speed > 64.999 && run.actor.vertical.speed < 65.0);
    run.step_with_grip(
        right,
        GripInput {
            held: false,
            motion: ClimbMotion::Down,
        },
    )
    .unwrap();
    assert_eq!(run.actor.vertical.speed, 80.0);
}

#[test]
fn scripted_encounter_queues_then_locks_room_controls() {
    use strawberry_parity::room_run::GripInput;

    let mut m = map();
    let level = &mut m.root.children[0].children[0];
    level.attributes[3].1 = Value::Int(232);
    let floor = "1".repeat(29);
    level.children[0].attributes[0].1 = Value::Text(format!("\n\n{floor}").into());
    level.children.push(Node {
        name: "entities",
        attributes: vec![],
        children: vec![Node {
            name: "npc",
            attributes: vec![
                ("npc", Value::Text("granny_00_house".into())),
                ("x", Value::Int(144)),
                ("y", Value::Int(16)),
            ],
            children: vec![],
        }],
    });
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(64, 24)).unwrap();
    let idle = RoomInput::from_code(b'0').unwrap();
    assert!(!run.story_walk_cue(0));
    assert!(!run.story_finish());
    for _ in 0..3 {
        run.step_with_story(idle, GripInput::default()).unwrap();
        assert!(!run.story_locked());
    }
    let right_jump = RoomInput::from_code(b'3').unwrap();
    for _ in 0..4 {
        let tick = run
            .step_with_story(right_jump, GripInput::default())
            .unwrap();
        assert!(run.story_locked());
        assert!(!tick.motion.jumped);
        assert_eq!(run.actor.horizontal.position(), 64);
        assert_eq!(run.actor.vertical.axis.position(), 24);
    }

    assert!(!run.story_walk_cue(1));
    assert!(run.story_walk_cue(0));
    assert!(!run.story_walk_cue(0));
    for _ in 0..60 {
        run.step_with_story(idle, GripInput::default()).unwrap();
    }
    assert!(run.actor.horizontal.position() >= 88);
    assert!(run.story_walk_cue(1));
    assert!(!run.story_finish());
    for _ in 0..100 {
        run.step_with_story(idle, GripInput::default()).unwrap();
    }
    assert_eq!(run.actor.horizontal.position(), 160);
    assert!(run.story_finish());
    assert!(!run.story_locked());
    assert!(!run.story_finish());
    run.step_with_story(right_jump, GripInput::default())
        .unwrap();
    assert!(!run.story_locked());
}

#[test]
fn buffered_jump_fires_after_landing_and_clears_on_release() {
    let m = map();
    let mut actor = checkpoint(-20, 23);
    actor.vertical.speed = 80.0;
    let jump = RoomInput::from_code(b'1').unwrap();
    let neutral = RoomInput::from_code(b'0').unwrap();
    let mut buffered = RoomRun::load(&m, "lvl_test", actor).unwrap();
    buffered.enable_buffered_jump();
    let mut edge = RoomRun::load(&m, "lvl_test", actor).unwrap();
    let mut release = RoomRun::load(&m, "lvl_test", actor).unwrap();
    release.enable_buffered_jump();
    for runner in [&mut buffered, &mut edge, &mut release] {
        assert!(!runner.step(jump).unwrap().motion.jumped);
        assert_eq!(runner.actor.vertical.axis.position(), 24);
    }
    assert!(buffered.step(jump).unwrap().motion.jumped);
    assert!(!buffered.step(jump).unwrap().motion.jumped);
    assert!(!edge.step(jump).unwrap().motion.jumped);
    assert!(!release.step(neutral).unwrap().motion.jumped);
    assert!(release.step(jump).unwrap().motion.jumped);
}

#[test]
fn buffered_jump_expires_while_held_without_eligibility() {
    let m = map();
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-20, 12)).unwrap();
    run.enable_buffered_jump();
    let jump = RoomInput::from_code(b'1').unwrap();
    let mut landed = false;
    for _ in 0..18 {
        let tick = run.step(jump).unwrap();
        assert!(!tick.motion.jumped);
        landed |= tick.motion.before_move_grounded;
    }
    assert!(landed);
}

#[test]
fn side_handoff_keeps_buffered_mode_in_the_next_room() {
    use strawberry_parity::room_run::SideExit;

    let mut m = adjacent_map();
    m.root.children[0].children[1].children.push(Node {
        name: "solids",
        attributes: vec![("innerText", Value::Text("0000\n0000\n1111".into()))],
        children: vec![],
    });
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-16, 24)).unwrap();
    run.enable_buffered_jump();
    let right = RoomInput::from_code(b'2').unwrap();
    let mut next = (0..60)
        .find_map(|_| {
            (run.step(right).unwrap().side_exit == Some(SideExit::Right))
                .then(|| run.enter_side_room(&m, SideExit::Right).unwrap())
        })
        .expect("expected right exit");

    // Set up an airborne press just above the destination floor.
    next.actor.vertical = NormalVertical::new(PixelAxis::new(23), 80.0);
    let jump = RoomInput::from_code(b'1').unwrap();
    assert!(!next.step(jump).unwrap().motion.jumped);
    assert_eq!(next.actor.vertical.axis.position(), 24);
    assert!(next.step(jump).unwrap().motion.jumped);
}

fn bridge_map() -> Map<'static> {
    let mut m = map();
    let level = &mut m.root.children[0].children[0];
    level.attributes = vec![
        ("name", Value::Text("lvl_test".into())),
        ("x", Value::Byte(0)),
        ("y", Value::Byte(0)),
        ("width", Value::Byte(240)),
        ("height", Value::Byte(80)),
    ];
    let gap = |x| Node {
        name: "node",
        attributes: vec![("x", Value::Int(x))],
        children: vec![],
    };
    level.children = vec![Node {
        name: "entities",
        attributes: vec![],
        children: vec![
            Node {
                name: "bridge",
                attributes: vec![
                    ("x", Value::Byte(0)),
                    ("y", Value::Byte(32)),
                    ("width", Value::Byte(200)),
                ],
                children: vec![gap(199), gap(200)],
            },
            Node {
                name: "jumpThru",
                attributes: vec![
                    ("x", Value::Byte(0)),
                    ("y", Value::Byte(56)),
                    ("width", Value::Byte(16)),
                ],
                children: vec![],
            },
            Node {
                name: "player",
                attributes: vec![("x", Value::Byte(6)), ("y", Value::Byte(32))],
                children: vec![],
            },
        ],
    }];
    m
}

#[test]
fn bridge_plank_remains_solid_until_its_world_timer_releases_it() {
    use strawberry_parity::{bridge::BridgeEvent, locomotion::CollisionProbe::Ground};

    let m = bridge_map();
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(112, 32)).unwrap();
    let dt = strawberry_parity::room_run::REFERENCE_DT;
    assert!(run
        .advance_bridge_world(true, dt, |_, _| unreachable!())
        .is_empty());
    run.enable_bridge_collapse().unwrap();
    let queued = run.advance_bridge_world(true, dt, |_, _| 0.1);
    assert_eq!(queued.first(), Some(&(0, BridgeEvent::Queued(0))));
    assert!(run.collision.blocks_standing(Ground, 6, 33));
    for _ in 0..4 {
        assert!(run
            .advance_bridge_world(false, dt, |_, _| unreachable!())
            .is_empty());
        assert!(run.collision.blocks_standing(Ground, 6, 33));
    }
    let released = run.advance_bridge_world(false, dt, |_, _| unreachable!());
    assert_eq!(released.first(), Some(&(0, BridgeEvent::Released(0))));
    assert!(!run.collision.blocks_standing(Ground, 6, 33));
    assert!(run.collision.blocks_standing(Ground, 6, 57));
    assert!(run.collision.blocks_standing(Ground, 180, 33));
}

#[test]
fn fall_waits_for_the_collider_and_reloads_before_returning_control() {
    use strawberry_parity::{
        locomotion::CollisionProbe::Ground,
        room_run::{GripInput, LifecycleEvent, REFERENCE_DT},
    };

    let m = bridge_map();
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(112, 32)).unwrap();
    run.enable_fall_lifecycle(&m);
    run.enable_bridge_collapse().unwrap();
    run.advance_bridge_world(true, REFERENCE_DT, |_, _| 0.1);
    for _ in 0..5 {
        run.advance_bridge_world(false, REFERENCE_DT, |_, _| unreachable!());
    }
    assert!(!run.collision.blocks_standing(Ground, 6, 33));
    let idle = RoomInput::from_code(b'0').unwrap();
    let right = RoomInput::from_code(b'2').unwrap();
    let grip = GripInput::default();
    // At feet y=95, the standing collider top is exactly bottom+4.
    run.actor = checkpoint(220, 95);
    assert_eq!(
        run.step_with_lifecycle(&m, idle, grip).unwrap().1,
        LifecycleEvent::Active
    );
    run.actor.vertical.speed = 160.0;
    assert_eq!(
        run.step_with_lifecycle(&m, idle, grip).unwrap().1,
        LifecycleEvent::Died
    );
    assert_eq!(run.actor.vertical.speed, 0.0);
    for _ in 0..66 {
        assert_eq!(
            run.step_with_lifecycle(&m, right, grip).unwrap().1,
            LifecycleEvent::Absent
        );
    }
    assert_eq!(
        run.step_with_lifecycle(&m, right, grip).unwrap().1,
        LifecycleEvent::Spawned
    );
    assert!(run.collision.blocks_standing(Ground, 6, 33));
    for _ in 0..35 {
        assert_eq!(
            run.step_with_lifecycle(&m, right, grip).unwrap().1,
            LifecycleEvent::Recovering
        );
        assert_eq!(run.actor, checkpoint(6, 32));
    }
    assert_eq!(
        run.step_with_lifecycle(&m, right, grip).unwrap().1,
        LifecycleEvent::ControlsReady
    );
    assert_eq!(run.actor, checkpoint(6, 32));
    assert_eq!(
        run.step_with_lifecycle(&m, right, grip).unwrap().1,
        LifecycleEvent::Active
    );
    assert!(run.actor.horizontal_speed > 0.0);
}

#[test]
fn a_room_with_multiple_spawn_markers_keeps_the_existing_bounds_stop() {
    use strawberry_parity::room_run::{GripInput, LifecycleEvent};
    let mut m = bridge_map();
    m.root.children[0].children[0].children[0]
        .children
        .push(Node {
            name: "player",
            attributes: vec![("x", Value::Byte(8)), ("y", Value::Byte(32))],
            children: vec![],
        });
    let mut actor = checkpoint(220, 79);
    actor.vertical.speed = 160.0;
    let mut run = RoomRun::load(&m, "lvl_test", actor).unwrap();
    run.enable_fall_lifecycle(&m);
    let (row, phase) = run
        .step_with_lifecycle(
            &m,
            RoomInput::from_code(b'0').unwrap(),
            GripInput::default(),
        )
        .unwrap();
    assert!(row.left_bounds);
    assert_eq!(phase, LifecycleEvent::Active);
}

#[test]
fn single_spawn_requires_one_valid_world_position() {
    let mut m = map();
    assert!(RoomRun::single_spawn(&m, "lvl_test").is_err());
    let spawn = || Node {
        name: "player",
        attributes: vec![("x", Value::Byte(12)), ("y", Value::Byte(16))],
        children: vec![],
    };
    m.root.children[0].children[0].children.push(Node {
        name: "entities",
        attributes: vec![],
        children: vec![spawn()],
    });
    assert_eq!(RoomRun::single_spawn(&m, "lvl_test").unwrap(), [-20, 24]);
    let entities = &mut m.root.children[0].children[0].children[1].children;
    entities.push(spawn());
    assert!(RoomRun::single_spawn(&m, "lvl_test").is_err());
    let entities = &mut m.root.children[0].children[0].children[1].children;
    entities.pop();
    entities[0].attributes[0].1 = Value::Byte(32);
    assert!(RoomRun::single_spawn(&m, "lvl_test").is_err());
}

#[test]
fn ordinary_dash_consumes_one_air_charge_and_refills_on_ground() {
    use strawberry_parity::{climb::ClimbMotion, room_run::GripInput};

    let mut m = map();
    let level = &mut m.root.children[0].children[0];
    level.attributes[1].1 = Value::Short(-96);
    level.attributes[3].1 = Value::Byte(128);
    level.attributes[4].1 = Value::Byte(128);
    let floor = "1".repeat(16);
    level.children[0].attributes[0].1 = Value::Text(format!("{}{}", "\n".repeat(14), floor).into());

    let neutral = RoomInput::from_code(b'0').unwrap();
    let grip = GripInput::default();
    let up = GripInput {
        motion: ClimbMotion::Up,
        ..grip
    };
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-72, 120)).unwrap();
    run.enable_ordinary_dash();
    run.step_with_dash(neutral, up, true).unwrap();
    for _ in 0..3 {
        run.step_with_dash(neutral, up, false).unwrap();
        assert_eq!(run.actor.vertical.axis.position(), 120);
    }
    for _ in 0..11 {
        run.step_with_dash(neutral, up, false).unwrap();
    }
    assert_eq!(run.actor.vertical.axis.position(), 78);
    assert_eq!(run.actor.vertical.speed, -120.0);
    run.step_with_dash(neutral, up, true).unwrap();
    assert!(run.actor.vertical.speed < -100.0);

    for _ in 0..90 {
        run.step_with_dash(neutral, grip, false).unwrap();
    }
    assert_eq!(run.actor.vertical.axis.position(), 120);
    run.step_with_dash(neutral, up, true).unwrap();
    for _ in 0..4 {
        run.step_with_dash(neutral, up, false).unwrap();
    }
    assert_eq!(run.actor.vertical.axis.position(), 116);

    m.name = "5-MirrorTemple";
    m.root.children[0].children[0].attributes[0].1 = Value::Text("lvl_b-07".into());
    let left = RoomInput::from_code(b'4').unwrap();
    let jump_left = RoomInput::from_code(b'5').unwrap();
    for (wait, recharged) in [(8, false), (9, true)] {
        let mut run = RoomRun::load(&m, "lvl_b-07", checkpoint(12, 120)).unwrap();
        run.enable_ordinary_dash();
        run.step_with_dash(left, grip, true).unwrap();
        for _ in 0..wait {
            run.step_with_dash(left, grip, false).unwrap();
        }
        assert!(
            run.step_with_dash(jump_left, grip, false)
                .unwrap()
                .motion
                .jumped
        );
        for _ in 0..19 {
            run.step_with_dash(jump_left, grip, false).unwrap();
        }
        run.step_with_dash(neutral, up, true).unwrap();
        for _ in 0..4 {
            run.step_with_dash(neutral, up, false).unwrap();
        }
        assert_eq!(run.actor.vertical.speed < -200.0, recharged, "wait={wait}");
    }
}

#[test]
fn upward_handoff_requires_preview_mode_and_locks_input_during_crossing() {
    use strawberry_parity::{
        movement::Direction,
        room_run::{GripInput, SideExit},
    };

    let mut m = map();
    m.root.children[0].children.push(Node {
        name: "level",
        attributes: vec![
            ("name", Value::Text("lvl_above".into())),
            ("x", Value::Short(-32)),
            ("y", Value::Short(-24)),
            ("width", Value::Byte(32)),
            ("height", Value::Byte(32)),
        ],
        children: vec![],
    });
    let mut actor = checkpoint(-16, 12);
    actor.vertical.speed = -120.0;
    actor.horizontal = PixelAxis::from_snapshot(-16, 0.25).unwrap();
    let neutral = RoomInput::from_code(b'0').unwrap();
    let mut legacy = RoomRun::load(&m, "lvl_test", actor).unwrap();
    assert_eq!(legacy.step(neutral).unwrap().side_exit, None);

    let mut origin = RoomRun::load(&m, "lvl_test", actor).unwrap();
    origin.enable_ordinary_dash();
    let exit = origin
        .step_with_dash(neutral, GripInput::default(), false)
        .unwrap();
    assert_eq!(exit.side_exit, Some(SideExit::Up));
    let mut above = origin.enter_side_room(&m, SideExit::Up).unwrap();
    assert_eq!(above.name, "lvl_above");
    assert_eq!(above.actor.horizontal_speed, 0.0);
    assert_eq!(above.actor.horizontal.remainder(), 0.25);
    assert_eq!(above.actor.vertical.speed, -105.0);
    let held = RoomInput {
        direction: Direction::Right,
        jump_held: true,
    };
    for _ in 0..40 {
        let row = above
            .step_with_dash(held, GripInput::default(), true)
            .unwrap();
        assert_eq!(row.side_exit, None);
        assert!(!row.motion.jumped && !row.left_bounds);
        assert_eq!(above.actor.horizontal.position(), -16);
        assert_eq!(above.actor.horizontal.remainder(), 0.0);
    }
    assert_eq!(above.actor.vertical.axis.position(), 3);
    above
        .step_with_dash(held, GripInput::default(), false)
        .unwrap();
    assert_eq!(above.actor.vertical.axis.position(), 1);
    assert!(above.actor.horizontal_speed > 0.0);
}

#[test]
fn spike_contact_reloads_the_unique_spawn_after_the_native_lock_windows() {
    use strawberry_parity::room_run::{GripInput, LifecycleEvent};

    let mut m = map();
    m.root.children[0].children[0].children.push(Node {
        name: "entities",
        attributes: vec![],
        children: vec![
            Node {
                name: "player",
                attributes: vec![("x", Value::Byte(4)), ("y", Value::Byte(16))],
                children: vec![],
            },
            Node {
                name: "spikesUp",
                attributes: vec![("x", Value::Byte(16)), ("y", Value::Byte(16))],
                children: vec![],
            },
        ],
    });
    let mut r = RoomRun::load(&m, "lvl_test", checkpoint(-14, 24)).unwrap();
    r.enable_ordinary_dash();
    r.enable_spike_respawn(&m).unwrap();
    assert_eq!(
        r.spike_rectangles().collect::<Vec<_>>(),
        vec![[-16, 21, -8, 24]]
    );
    let idle = RoomInput::from_code(b'0').unwrap();
    let mut next = || {
        r.step_with_dash_lifecycle(&m, idle, GripInput::default(), false)
            .unwrap()
            .1
    };
    assert_eq!(next(), LifecycleEvent::Died);
    for _ in 0..94 {
        assert_eq!(next(), LifecycleEvent::Absent);
    }
    assert_eq!(next(), LifecycleEvent::Spawned);
    for _ in 0..35 {
        assert_eq!(next(), LifecycleEvent::Recovering);
    }
    assert_eq!(next(), LifecycleEvent::ControlsReady);
    assert_eq!(next(), LifecycleEvent::Active);
    assert_eq!(r.actor.horizontal.position(), -28);
    assert_eq!(r.actor.vertical.axis.position(), 24);
}

#[test]
fn floor_spring_bounces_without_jump_input_and_ignores_disabled_springs() {
    use strawberry_parity::room_run::GripInput;

    let mut m = map();
    m.root.children[0].children[0].children.push(Node {
        name: "entities",
        attributes: vec![],
        children: vec![
            Node {
                name: "spring",
                attributes: vec![("x", Value::Byte(8)), ("y", Value::Byte(16))],
                children: vec![],
            },
            Node {
                name: "spring",
                attributes: vec![
                    ("x", Value::Byte(26)),
                    ("y", Value::Byte(16)),
                    ("playerCanUse", Value::Bool(false)),
                ],
                children: vec![],
            },
        ],
    });
    let mut actor = checkpoint(-24, 21);
    actor.vertical.speed = 20.0;
    let mut r = RoomRun::load(&m, "lvl_test", actor).unwrap();
    r.enable_floor_springs(&m).unwrap();
    assert_eq!(
        r.spring_rectangles().collect::<Vec<_>>(),
        vec![[-32, 18, -16, 24]]
    );
    let idle = RoomInput::from_code(b'0').unwrap();
    let grip = GripInput::default();
    // Offset the test room's top so the whole bounce stays inside.
    let level = &mut m.root.children[0].children[0];
    level.attributes[2].1 = Value::Short(-80);
    level.attributes[4].1 = Value::Short(128);
    level.children[0].attributes.clear();
    level.children[1].children[0].attributes[1].1 = Value::Byte(104);
    level.children[1].children[1].attributes[1].1 = Value::Byte(104);
    let mut r = RoomRun::load(&m, "lvl_test", actor).unwrap();
    r.enable_floor_springs(&m).unwrap();
    r.step_with_dash_lifecycle(&m, idle, grip, false).unwrap();
    assert_eq!(r.actor.vertical.axis.position(), 18);
    assert_eq!(r.actor.vertical.speed, -185.0);
    for _ in 0..11 {
        r.step_with_dash_lifecycle(&m, idle, grip, false).unwrap();
        assert_eq!(r.actor.vertical.speed, -185.0);
    }
    r.step_with_dash_lifecycle(&m, idle, grip, false).unwrap();
    assert!((-171.0..-169.0).contains(&r.actor.vertical.speed));
}

#[test]
fn enabled_zip_solid_keeps_the_rider_on_top_during_an_unobstructed_cycle() {
    use strawberry_parity::{locomotion::CollisionProbe, room_run::GripInput};

    let mut m = map();
    let room = &mut m.root.children[0].children[0];
    room.children[0].attributes[0].1 = Value::Text("0000\n0000\n0000".into());
    room.children.push(Node {
        name: "entities",
        attributes: vec![],
        children: vec![Node {
            name: "zipMover",
            attributes: vec![
                ("x", Value::Byte(4)),
                ("y", Value::Byte(16)),
                ("width", Value::Byte(8)),
                ("height", Value::Byte(6)),
            ],
            children: vec![Node {
                name: "node",
                attributes: vec![("x", Value::Byte(16)), ("y", Value::Byte(14))],
                children: vec![],
            }],
        }],
    });
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-24, 24)).unwrap();
    assert!(!run.collision.blocks_standing(CollisionProbe::Ground, 8, 17));
    run.enable_ordinary_dash();
    run.enable_zip_movers(&m).unwrap();
    assert!(run.collision.blocks_standing(CollisionProbe::Ground, 8, 17));
    assert!(run.collision.blocks_standing(CollisionProbe::Up, 8, 24));
    let idle = RoomInput::from_code(b'0').unwrap();
    for tick in 1..=188 {
        let (row, _) = run
            .step_with_dash_lifecycle(&m, idle, GripInput::default(), false)
            .unwrap();
        let [left, top, _, _] = run.zip_rectangles().next().unwrap();
        assert_eq!(i64::from(run.actor.horizontal.position()), left + 4);
        assert_eq!(i64::from(run.actor.vertical.axis.position()), top);
        assert!(row.motion.before_move_grounded);
        if tick == 37 {
            assert_eq!((left, top), (-16, 22));
        }
    }
    assert_eq!(run.zip_rectangles().next(), Some([-28, 24, -20, 30]));
}

#[test]
fn spike_checkpoint_uses_room_entry_and_breaks_ties_in_authored_order() {
    let mut m = map();
    let spawn = |x| Node {
        name: "player",
        attributes: vec![("x", Value::Byte(x)), ("y", Value::Byte(16))],
        children: vec![],
    };
    let room = &mut m.root.children[0].children[0];
    room.children.push(Node {
        name: "entities",
        attributes: vec![],
        children: vec![spawn(24), spawn(32), spawn(8)],
    });
    let cases = [(-24, -24), (-8, -8), (-16, -8)];
    for (entry, expected) in cases {
        let mut run = RoomRun::load(&m, "lvl_test", checkpoint(entry, 24)).unwrap();
        run.actor = checkpoint(-31, 24);
        run.enable_spike_respawn(&m).unwrap();
        assert_eq!(run.spike_respawn_point(), Some([expected, 24]));
    }
    assert!((0..4).all(|i| RoomRun::spawn_at(&m, "lvl_test", i).is_err()));
}

fn dash_block_room(can_dash: bool, wall: bool) -> Map<'static> {
    let mut m = map();
    let level = &mut m.root.children[0].children[0];
    level.attributes[1].1 = Value::Short(-96);
    level.attributes[3].1 = Value::Byte(128);
    level.attributes[4].1 = Value::Byte(128);
    let mid = if wall { "0000001000000000" } else { "" };
    level.children[0].attributes[0].1 =
        Value::Text(format!("{}{}\n{}", "\n".repeat(13), mid, "1".repeat(16)).into());
    level.children.push(Node {
        name: "entities",
        attributes: vec![],
        children: vec![Node {
            name: "dashBlock",
            attributes: vec![
                ("x", Value::Byte(48)),
                ("y", Value::Byte(104)),
                ("width", Value::Byte(16)),
                ("height", Value::Byte(8)),
                ("canDash", Value::Bool(can_dash)),
            ],
            children: vec![],
        }],
    });
    m
}

#[test]
fn horizontal_burst_breaks_dash_block_at_contact_without_a_second_move() {
    use strawberry_parity::room_run::GripInput;

    let m = dash_block_room(true, false);
    for (start, contact, input, speed) in [(-57, -52, b'2', -120.0), (-22, -28, b'4', 120.0)] {
        let mut run = RoomRun::load(&m, "lvl_test", checkpoint(start, 120)).unwrap();
        run.enable_ordinary_dash();
        run.enable_dash_blocks(&m).unwrap();
        let direction = RoomInput::from_code(input).unwrap();
        let neutral = RoomInput::from_code(b'0').unwrap();
        assert_eq!(
            run.dash_block_rectangles().collect::<Vec<_>>(),
            [[-48, 112, -32, 120]]
        );
        for frame in 0..5 {
            let tick = run
                .step_with_dash(direction, GripInput::default(), frame == 0)
                .unwrap();
            assert!(!tick.motion.blocked_x);
            assert_eq!(run.dash_block_rectangles().count(), 1);
        }
        let tick = run
            .step_with_dash(direction, GripInput::default(), false)
            .unwrap();
        assert!(tick.motion.blocked_x);
        assert!(!tick.motion.blocked_y);
        assert_eq!(run.dash_block_rectangles().count(), 0);
        assert_eq!(run.actor.horizontal.position(), contact);
        assert_eq!(run.actor.horizontal_speed, speed);
        assert_eq!(run.actor.vertical.axis.position(), 120);
        assert_eq!(run.actor.vertical.speed, -120.0);
        for frame in 1..=8 {
            run.step_with_dash(neutral, GripInput::default(), false)
                .unwrap();
            assert_eq!(run.actor.vertical.axis.position(), 120 - 2 * frame);
            assert_eq!(run.actor.vertical.speed, -120.0);
        }
        for _ in 0..2 {
            run.step_with_dash(neutral, GripInput::default(), false)
                .unwrap();
        }
        assert!(run.actor.vertical.speed > -120.0);
    }
}

#[test]
fn walking_disabled_flag_terrain_and_diagonal_contacts_do_not_break_blocks() {
    use strawberry_parity::{climb::ClimbMotion, room_run::GripInput};

    let right = RoomInput::from_code(b'2').unwrap();
    let plain = GripInput::default();
    for (can_dash, wall, motion, pressed) in [
        (true, false, ClimbMotion::Hold, false),
        (false, false, ClimbMotion::Hold, true),
        (true, true, ClimbMotion::Hold, true),
        (true, false, ClimbMotion::Up, true),
    ] {
        let m = dash_block_room(can_dash, wall);
        let x = if motion == ClimbMotion::Up { -54 } else { -57 };
        let mut run = RoomRun::load(&m, "lvl_test", checkpoint(x, 120)).unwrap();
        run.enable_ordinary_dash();
        run.enable_dash_blocks(&m).unwrap();
        let mut hit = false;
        for frame in 0..30 {
            let row = run
                .step_with_dash(right, GripInput { motion, ..plain }, pressed && frame == 0)
                .unwrap();
            if row.motion.blocked_x {
                assert_eq!(run.actor.horizontal_speed, 0.0);
                hit = true;
                break;
            }
        }
        assert!(
            hit,
            "missing collision: {can_dash}, {wall}, {motion:?}, {pressed}"
        );
        assert_eq!(run.dash_block_rectangles().count(), 1);
    }
}

fn mark_dash_block_persistent(level: &mut Node<'static>, permanent: bool) {
    level.children[1].children[0].attributes.extend([
        ("id", Value::Int(17)),
        ("permanent", Value::Bool(permanent)),
    ]);
}

fn break_first_dash_block(run: &mut RoomRun) {
    use strawberry_parity::room_run::GripInput;
    let right = RoomInput::from_code(b'2').unwrap();
    for frame in 0..6 {
        run.step_with_dash(right, GripInput::default(), frame == 0)
            .unwrap();
    }
    assert_eq!(run.dash_block_rectangles().count(), 0);
}

#[test]
fn permanent_dash_break_survives_death_but_nonpermanent_break_does_not() {
    use strawberry_parity::room_run::{GripInput, LifecycleEvent};

    for permanent in [true, false] {
        let mut m = dash_block_room(true, false);
        let level = &mut m.root.children[0].children[0];
        mark_dash_block_persistent(level, permanent);
        level.children[1].children.extend([
            Node {
                name: "player",
                attributes: vec![("x", Value::Byte(8)), ("y", Value::Byte(112))],
                children: vec![],
            },
            Node {
                name: "spikesUp",
                attributes: vec![("x", Value::Byte(24)), ("y", Value::Byte(112))],
                children: vec![],
            },
        ]);
        let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-57, 120)).unwrap();
        run.enable_ordinary_dash();
        run.enable_dash_blocks(&m).unwrap();
        run.enable_spike_respawn(&m).unwrap();
        break_first_dash_block(&mut run);
        run.actor = checkpoint(-70, 120);
        let idle = RoomInput::from_code(b'0').unwrap();
        let mut event = || {
            run.step_with_dash_lifecycle(&m, idle, GripInput::default(), false)
                .unwrap()
                .1
        };
        assert_eq!(event(), LifecycleEvent::Died);
        for _ in 0..94 {
            assert_eq!(event(), LifecycleEvent::Absent);
        }
        assert_eq!(event(), LifecycleEvent::Spawned);
        assert_eq!(run.dash_block_rectangles().count(), usize::from(!permanent));
        assert_eq!(run.spike_respawn_point(), Some([-88, 120]));
        let mut reset = RoomRun::load(&m, "lvl_test", checkpoint(-57, 120)).unwrap();
        reset.enable_dash_blocks(&m).unwrap();
        assert_eq!(reset.dash_block_rectangles().count(), 1);
    }
}

#[test]
fn dash_breaks_are_room_scoped_across_round_trip() {
    use strawberry_parity::room_run::{GripInput, SideExit};

    for permanent in [true, false] {
        let mut m = dash_block_room(true, false);
        let first = &mut m.root.children[0].children[0];
        mark_dash_block_persistent(first, permanent);
        let mut second = dash_block_room(true, false)
            .root
            .children
            .remove(0)
            .children
            .remove(0);
        second.attributes[0].1 = Value::Text("lvl_next".into());
        second.attributes[1].1 = Value::Int(32);
        mark_dash_block_persistent(&mut second, true);
        m.root.children[0].children.push(second);

        let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-57, 120)).unwrap();
        run.enable_ordinary_dash();
        run.enable_dash_blocks(&m).unwrap();
        break_first_dash_block(&mut run);
        run.actor = checkpoint(28, 120);
        let cross = |r: &mut RoomRun, code| {
            let input = RoomInput::from_code(code).unwrap();
            (0..20)
                .find_map(|_| {
                    r.step_with_dash(input, GripInput::default(), false)
                        .unwrap()
                        .side_exit
                })
                .unwrap()
        };
        let right = cross(&mut run, b'2');
        assert_eq!(right, SideExit::Right);
        let mut next = run.enter_side_room(&m, right).unwrap();
        assert_eq!(next.dash_block_rectangles().count(), 1);

        let left = cross(&mut next, b'4');
        assert_eq!(left, SideExit::Left);
        let back = next.enter_side_room(&m, left).unwrap();
        assert_eq!(
            back.dash_block_rectangles().count(),
            usize::from(!permanent)
        );
    }
}

#[test]
fn permanent_dash_block_ids_must_exist_and_be_unique_in_each_room() {
    let mut m = dash_block_room(true, false);
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-57, 120)).unwrap();
    let level = &mut m.root.children[0].children[0];
    mark_dash_block_persistent(level, true);
    let mut other = dash_block_room(true, false)
        .root
        .children
        .remove(0)
        .children
        .remove(0);
    mark_dash_block_persistent(&mut other, true);
    let a = other.children[1].children.remove(0);
    level.children[1].children.push(a);
    assert!(run.enable_dash_blocks(&m).is_err());
    let entities = &mut m.root.children[0].children[0].children[1].children;
    entities.pop();
    entities[0].attributes.retain(|(key, _)| *key != "id");
    assert!(run.enable_dash_blocks(&m).is_err());
}

fn dash_refill_room() -> Map<'static> {
    let mut m = map();
    let level = &mut m.root.children[0].children[0];
    level.attributes[1].1 = Value::Short(-96);
    level.attributes[3].1 = Value::Short(384);
    level.attributes[4].1 = Value::Short(768);
    level.children.clear();
    level.children.push(Node {
        name: "entities",
        attributes: vec![],
        children: vec![
            Node {
                name: "refill",
                attributes: vec![("x", Value::Byte(54)), ("y", Value::Byte(112))],
                children: vec![],
            },
            Node {
                name: "refill",
                attributes: vec![
                    ("x", Value::Byte(54)),
                    ("y", Value::Byte(112)),
                    ("oneUse", Value::Bool(true)),
                ],
                children: vec![],
            },
            Node {
                name: "refill",
                attributes: vec![
                    ("x", Value::Byte(54)),
                    ("y", Value::Byte(112)),
                    ("twoDash", Value::Bool(true)),
                ],
                children: vec![],
            },
        ],
    });
    m
}

#[test]
fn dash_refill_stays_at_full_charge_and_funds_a_second_air_dash() {
    use strawberry_parity::room_run::GripInput;

    let m = dash_refill_room();
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-52, 120)).unwrap();
    run.enable_ordinary_dash();
    run.enable_dash_refills(&m).unwrap();
    assert_eq!(
        run.dash_refill_markers().collect::<Vec<_>>(),
        [[-47, 115, -37, 125]]
    );
    run.step_with_dash_lifecycle(
        &m,
        RoomInput::from_code(b'0').unwrap(),
        GripInput::default(),
        false,
    )
    .unwrap();
    assert_eq!(run.dash_refill_markers().count(), 1);
    let right = RoomInput::from_code(b'2').unwrap();
    for frame in 0..15 {
        let (r, _) = run
            .step_with_dash_lifecycle(&m, right, GripInput::default(), frame == 0)
            .unwrap();
        assert!(!r.motion.before_move_grounded);
        assert_eq!(run.dash_refill_markers().count(), 0);
    }
    run.step_with_dash_lifecycle(&m, right, GripInput::default(), true)
        .unwrap();
    assert_eq!(run.actor.horizontal_speed, 0.0);
    for _ in 0..4 {
        run.step_with_dash_lifecycle(&m, right, GripInput::default(), false)
            .unwrap();
    }
    assert_eq!(run.actor.horizontal_speed, 240.0);
}

#[test]
fn repeatable_dash_refill_clock_pauses_during_dash_freeze() {
    use strawberry_parity::room_run::GripInput;
    let m = dash_refill_room();
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-52, 120)).unwrap();
    run.enable_ordinary_dash();
    run.enable_dash_refills(&m).unwrap();
    let right = RoomInput::from_code(b'2').unwrap();
    let idle = RoomInput::from_code(b'0').unwrap();
    for age in 0..=152 {
        run.step_with_dash_lifecycle(
            &m,
            if age <= 14 { right } else { idle },
            GripInput::default(),
            age == 0,
        )
        .unwrap();
        assert_eq!(
            run.dash_refill_markers().count(),
            usize::from(age == 152),
            "age {age}"
        );
    }
}

#[test]
fn a_midburst_pickup_adds_one_freeze_at_strict_contact() {
    use strawberry_parity::room_run::GripInput;
    let m = dash_refill_room();
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-54, 120)).unwrap();
    run.enable_ordinary_dash();
    run.enable_dash_refills(&m).unwrap();
    let right = RoomInput::from_code(b'2').unwrap();
    let idle = RoomInput::from_code(b'0').unwrap();
    for age in 0..=156 {
        run.step_with_dash_lifecycle(
            &m,
            if age <= 18 { right } else { idle },
            GripInput::default(),
            age == 0,
        )
        .unwrap();
        assert_eq!(
            run.dash_refill_markers().count(),
            usize::from(age < 4 || age == 156),
            "age {age}"
        );
        if age <= 8 {
            assert_eq!(
                run.actor.horizontal.position(),
                if age < 4 {
                    -54
                } else if age < 8 {
                    -50
                } else {
                    -46
                }
            );
        }
    }
}

#[test]
fn free_dash_exit_keeps_half_gravity_near_the_apex_without_jump_input() {
    use strawberry_parity::{climb::ClimbMotion, room_run::GripInput};

    let m = dash_refill_room();
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-52, 200)).unwrap();
    run.enable_ordinary_dash();
    let neutral = RoomInput::from_code(b'0').unwrap();
    let up = GripInput {
        motion: ClimbMotion::Up,
        ..GripInput::default()
    };
    for age in 0..15 {
        run.step_with_dash(neutral, up, age == 0).unwrap();
    }
    assert_eq!(run.actor.vertical.speed, -120.0);
    for _ in 0..6 {
        run.step_with_dash(neutral, GripInput::default(), false)
            .unwrap();
    }
    let previous = run.actor.vertical.speed;
    assert!((previous - -30.0).abs() < 0.001);
    for _ in 0..5 {
        let old = run.actor.vertical.speed;
        run.step_with_dash(neutral, GripInput::default(), false)
            .unwrap();
        assert!((run.actor.vertical.speed - old - 7.5).abs() < 0.001);
    }
}

#[test]
fn horizontal_tile_contact_keeps_the_dash_until_its_scheduled_exit() {
    use strawberry_parity::room_run::GripInput;
    let m = dash_block_room(true, true);
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-57, 120)).unwrap();
    run.enable_ordinary_dash();
    let right = RoomInput::from_code(b'2').unwrap();
    let left = RoomInput::from_code(b'4').unwrap();
    for age in 0..15 {
        let row = run
            .step_with_dash(
                if age < 6 { right } else { left },
                GripInput::default(),
                age == 0,
            )
            .unwrap();
        assert_eq!(row.motion.blocked_x, age >= 5);
        if age >= 5 {
            assert_eq!(run.actor.horizontal.position(), -52);
            assert_eq!(run.actor.horizontal_speed, 0.0);
        }
    }
    run.step_with_dash(left, GripInput::default(), false)
        .unwrap();
    assert!(run.actor.horizontal_speed < 0.0);
}

#[test]
fn a_diagonal_dash_resumes_lateral_motion_after_clearing_a_tile_corner() {
    use strawberry_parity::{climb::ClimbMotion, room_run::GripInput};
    let m = dash_block_room(true, true);
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-55, 116)).unwrap();
    run.enable_ordinary_dash();
    let right = RoomInput::from_code(b'2').unwrap();
    let up = GripInput {
        motion: ClimbMotion::Up,
        ..GripInput::default()
    };
    for age in 0..=6 {
        let row = run.step_with_dash(right, up, age == 0).unwrap();
        assert_eq!(row.motion.blocked_x, age == 5);
        if age == 5 {
            assert_eq!(run.actor.horizontal.position(), -52);
            assert_eq!(run.actor.horizontal_speed, 0.0);
        }
    }
    assert!(run.actor.horizontal.position() > -52);
    assert!(run.actor.horizontal_speed > 169.0);
    assert!(run.actor.vertical.speed < -169.0);
}

fn redirect_map(with_node: bool) -> Map<'static> {
    let mut m = map();
    let level = &mut m.root.children[0].children[0];
    let spawn = |x| Node {
        name: "player",
        attributes: vec![("x", Value::Byte(x)), ("y", Value::Byte(16))],
        children: vec![],
    };
    level.children.push(Node {
        name: "entities",
        attributes: vec![],
        children: vec![
            spawn(4),
            spawn(19),
            Node {
                name: "spikesUp",
                attributes: vec![("x", Value::Byte(24)), ("y", Value::Byte(16))],
                children: vec![],
            },
        ],
    });
    let target = Node {
        name: "node",
        attributes: vec![("x", Value::Byte(20)), ("y", Value::Byte(14))],
        children: vec![],
    };
    level.children.push(Node {
        name: "triggers",
        attributes: vec![],
        children: vec![Node {
            name: "changeRespawnTrigger",
            attributes: vec![
                ("x", Value::Byte(12)),
                ("y", Value::Byte(8)),
                ("width", Value::Byte(8)),
                ("height", Value::Byte(8)),
            ],
            children: if with_node { vec![target] } else { vec![] },
        }],
    });
    m
}

#[test]
fn checkpoint_redirect_requires_overlap_and_survives_spike_death() {
    use strawberry_parity::room_run::{GripInput, LifecycleEvent};
    let m = redirect_map(true);
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-28, 24)).unwrap();
    run.enable_ordinary_dash();
    run.enable_spike_respawn(&m).unwrap();
    let idle = RoomInput::from_code(b'0').unwrap();
    assert_eq!(run.spike_respawn_point(), Some([-28, 24]));
    run.actor = checkpoint(-24, 24);
    run.step_with_dash_lifecycle(&m, idle, GripInput::default(), false)
        .unwrap();
    assert_eq!(run.spike_respawn_point(), Some([-28, 24]));
    run.actor = checkpoint(-23, 24);
    run.step_with_dash_lifecycle(&m, idle, GripInput::default(), false)
        .unwrap();
    assert_eq!(run.spike_respawn_point(), Some([-13, 24]));
    run.actor = checkpoint(-6, 24);
    let mut event = || {
        run.step_with_dash_lifecycle(&m, idle, GripInput::default(), false)
            .unwrap()
            .1
    };
    assert_eq!(event(), LifecycleEvent::Died);
    for _ in 0..94 {
        assert_eq!(event(), LifecycleEvent::Absent);
    }
    assert_eq!(event(), LifecycleEvent::Spawned);
    assert_eq!(run.actor.horizontal.position(), -13);
    assert_eq!(run.spike_respawn_point(), Some([-13, 24]));
}

#[test]
fn no_node_checkpoint_redirect_uses_the_center_and_does_not_disable_spikes() {
    use strawberry_parity::room_run::{GripInput, LifecycleEvent};
    let m = redirect_map(false);
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-28, 24)).unwrap();
    run.enable_ordinary_dash();
    run.enable_spike_respawn(&m).unwrap();
    assert_eq!(run.spike_respawn_point(), Some([-28, 24]));
    assert_eq!(run.spike_rectangles().count(), 1);
    let idle = RoomInput::from_code(b'0').unwrap();
    run.actor = checkpoint(-24, 24);
    run.step_with_dash_lifecycle(&m, idle, GripInput::default(), false)
        .unwrap();
    assert_eq!(run.spike_respawn_point(), Some([-28, 24]));
    run.actor = checkpoint(-23, 24);
    run.step_with_dash_lifecycle(&m, idle, GripInput::default(), false)
        .unwrap();
    assert_eq!(run.spike_respawn_point(), Some([-13, 24]));
    run.actor = checkpoint(-6, 24);
    assert_eq!(
        run.step_with_dash_lifecycle(&m, idle, GripInput::default(), false)
            .unwrap()
            .1,
        LifecycleEvent::Died
    );
    for _ in 0..94 {
        assert_eq!(
            run.step_with_dash_lifecycle(&m, idle, GripInput::default(), false)
                .unwrap()
                .1,
            LifecycleEvent::Absent
        );
    }
    assert_eq!(
        run.step_with_dash_lifecycle(&m, idle, GripInput::default(), false)
            .unwrap()
            .1,
        LifecycleEvent::Spawned
    );
    assert_eq!(run.actor.horizontal.position(), -13);
}

#[test]
fn a_redirect_does_not_choose_a_spawn_enclosed_by_solid_terrain() {
    use strawberry_parity::room_run::GripInput;
    let mut m = redirect_map(false);
    let solids = &mut m.root.children[0].children[0].children[0];
    solids.attributes[0].1 = Value::Text("0000\n0010\n1111".into());
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-28, 24)).unwrap();
    run.enable_ordinary_dash();
    run.enable_spike_respawn(&m).unwrap();
    run.actor = checkpoint(-23, 24);
    run.step_with_dash_lifecycle(
        &m,
        RoomInput::from_code(b'0').unwrap(),
        GripInput::default(),
        false,
    )
    .unwrap();
    assert_eq!(run.spike_respawn_point(), Some([-28, 24]));
}

#[test]
fn dash_refill_requires_strict_overlap_at_all_edges() {
    use strawberry_parity::room_run::GripInput;
    let m = dash_refill_room();
    let idle = RoomInput::from_code(b'0').unwrap();
    for (x, y, intact) in [
        (-53, 113, true),
        (-53, 114, true),
        (-53, 115, false),
        (-54, 115, true),
        (-42, 114, true),
        (-42, 115, false),
        (-42, 138, false),
        (-42, 139, true),
        (-42, 140, true),
    ] {
        let mut r = RoomRun::load(&m, "lvl_test", checkpoint(x, y)).unwrap();
        r.enable_ordinary_dash();
        r.enable_dash_refills(&m).unwrap();
        r.step_with_dash_lifecycle(&m, idle, GripInput::default(), true)
            .unwrap();
        assert_eq!(
            r.dash_refill_markers().count(),
            usize::from(intact),
            "actor at {x},{y}"
        );
    }
}

#[test]
fn grounded_down_diagonal_dash_uses_a_short_horizontal_slide() {
    use strawberry_parity::{climb::ClimbMotion, room_run::GripInput};

    let mut m = dash_refill_room();
    let level = &mut m.root.children[0].children[0];
    level.children.push(Node {
        name: "solids",
        attributes: vec![(
            "innerText",
            Value::Text(format!("{}{}", "\n".repeat(14), "1".repeat(48)).into()),
        )],
        children: vec![],
    });
    let down = GripInput {
        held: false,
        motion: ClimbMotion::Down,
    };
    let idle = RoomInput::from_code(b'0').unwrap();
    for (preduck, code, sign) in [(false, b'2', 1.0), (true, b'2', 1.0), (true, b'4', -1.0)] {
        let start = -12;
        let mut r = RoomRun::load(&m, "lvl_test", checkpoint(start, 120)).unwrap();
        r.enable_ordinary_dash();
        if preduck {
            for _ in 0..4 {
                r.step_with_dash(idle, down, false).unwrap();
                assert_eq!(r.collider_height(), 6);
            }
        }
        let travel = RoomInput::from_code(code).unwrap();
        for age in 0..=14 {
            r.step_with_dash(travel, down, age == 0).unwrap();
            assert_eq!(r.collider_height(), 6);
            assert_eq!(r.actor.vertical.axis.position(), 120);
            assert_eq!(r.actor.vertical.speed, 0.0);
            let expected: f32 = match age {
                0..=3 => 0.0,
                4..=13 => 203.64676,
                _ => 160.0,
            };
            assert_eq!(r.actor.horizontal_speed, sign * expected);
        }
        r.step_with_dash(travel, down, true).unwrap();
        assert_eq!(
            r.actor.horizontal_speed, 0.0,
            "grounded exit restored its charge"
        );
    }
}

#[test]
fn a_falling_duck_stands_only_after_clearing_an_overhang() {
    use strawberry_parity::{climb::ClimbMotion, room_run::GripInput};
    let mut m = map();
    let level = &mut m.root.children[0].children[0];
    level.children[0].attributes[0].1 = Value::Text("0000\n0100\n1000".into());
    let idle = RoomInput::from_code(b'0').unwrap();
    let down = GripInput {
        held: false,
        motion: ClimbMotion::Down,
    };
    let mut r = RoomRun::load(&m, "lvl_test", checkpoint(-28, 24)).unwrap();
    r.step_with_grip(idle, down).unwrap();
    assert_eq!(r.collider_height(), 6);

    r.actor.horizontal = PixelAxis::new(-20);
    r.actor.vertical.axis = PixelAxis::new(24);
    r.step_with_grip(idle, GripInput::default()).unwrap();
    assert_eq!(r.collider_height(), 6, "standing would hit the overhang");

    r.actor.horizontal = PixelAxis::new(-12);
    r.actor.vertical.axis = PixelAxis::new(24);
    r.actor.vertical.speed = -40.0;
    r.step_with_grip(idle, GripInput::default()).unwrap();
    assert_eq!(r.collider_height(), 6, "the actor is still rising");

    r.actor.vertical.axis = PixelAxis::new(24);
    r.actor.vertical.speed = 40.0;
    r.step_with_grip(idle, GripInput::default()).unwrap();
    assert_eq!(r.collider_height(), 6, "ground grace has not expired");
    for _ in 0..5 {
        r.step_with_grip(idle, GripInput::default()).unwrap();
    }
    assert_eq!(
        r.collider_height(),
        11,
        "the full collider is clear during the fall"
    );
}

#[test]
fn timed_lateral_handoff_preserves_the_active_dash_and_locks_input() {
    use strawberry_parity::room_run::{GripInput, SideExit};
    let m = adjacent_map();
    let mut r = RoomRun::load(&m, "lvl_test", checkpoint(-14, 24)).unwrap();
    r.enable_ordinary_dash();
    r.enable_timed_side_handoffs();
    let right = RoomInput::from_code(b'2').unwrap();
    let left = RoomInput::from_code(b'4').unwrap();
    let mut pending = None;
    for age in 0..15 {
        let row = r
            .step_with_dash(right, GripInput::default(), age == 0)
            .unwrap();
        if let Some(side) = row.side_exit {
            pending = Some(side);
            break;
        }
    }
    assert_eq!(pending, Some(SideExit::Right));
    assert_eq!(r.actor.horizontal.position(), -2);
    r.actor.horizontal = PixelAxis::from_snapshot(-2, -0.25).unwrap();
    let mut next = r.enter_side_room(&m, SideExit::Right).unwrap();
    assert_eq!(next.actor.horizontal.position(), -2);
    assert_eq!(next.actor.horizontal_speed, 240.0);
    for age in 1..=40 {
        let row = next
            .step_with_dash(left, GripInput::default(), age % 2 == 0)
            .unwrap();
        assert_eq!(row.side_exit, None);
        assert!(!row.left_bounds);
        assert_eq!(next.actor.horizontal.position(), (age - 2).min(4));
        assert_eq!(
            next.actor.horizontal.remainder(),
            if age < 6 { -0.25 } else { 0.0 }
        );
        assert_eq!(next.actor.horizontal_speed, 240.0);
    }
    next.step_with_dash(left, GripInput::default(), false)
        .unwrap();
    assert_eq!(next.actor.horizontal.position(), 8);
    assert_eq!(next.actor.horizontal_speed, 240.0);
}

#[test]
fn horizontal_dash_snaps_to_a_floor_only_within_the_three_pixel_probe() {
    use strawberry_parity::room_run::GripInput;
    let mut m = dash_refill_room();
    let level = &mut m.root.children[0].children[0];
    level.children.push(Node {
        name: "solids",
        attributes: vec![(
            "innerText",
            Value::Text(format!("{}{}", "\n".repeat(14), "1".repeat(48)).into()),
        )],
        children: vec![],
    });
    let right = RoomInput::from_code(b'2').unwrap();
    let jump = RoomInput::from_code(b'3').unwrap();
    for (y, expected) in [(118, 120), (117, 117)] {
        let mut r = RoomRun::load(&m, "lvl_test", checkpoint(-72, y)).unwrap();
        r.enable_ordinary_dash();
        for i in 0..15 {
            r.step_with_dash(right, GripInput::default(), i == 0)
                .unwrap();
        }
        let row = r
            .step_with_dash(right, GripInput::default(), false)
            .unwrap();
        assert!(!row.motion.before_move_grounded);
        assert_eq!(r.actor.vertical.axis.position(), expected);
        let row = r.step_with_dash(jump, GripInput::default(), false).unwrap();
        assert_eq!(row.motion.jumped, y == 118);
    }
}

#[test]
fn raw_dash_input_can_outwait_cooldown_but_release_and_expiry_cancel_it() {
    use strawberry_parity::{
        climb::ClimbMotion,
        room_run::{DashInput, GripInput, SideExit},
    };

    let mut m = map();
    m.root.children[0].children.push(Node {
        name: "level",
        attributes: vec![
            ("name", Value::Text("lvl_above".into())),
            ("x", Value::Short(-32)),
            ("y", Value::Short(-120)),
            ("width", Value::Byte(32)),
            ("height", Value::Byte(128)),
        ],
        children: vec![],
    });
    let idle = RoomInput::from_code(b'0').unwrap();
    let grip = GripInput::default();
    for (press_tick, release_tick, should_dash) in [(11, 99, true), (11, 12, false), (7, 99, false)]
    {
        let mut origin = RoomRun::load(&m, "lvl_test", checkpoint(-16, 24)).unwrap();
        origin.enable_ordinary_dash();
        let up = GripInput {
            motion: ClimbMotion::Up,
            ..grip
        };
        let exit = (0..15).find_map(|i| origin.step_with_dash(idle, up, i == 0).unwrap().side_exit);
        assert_eq!(exit, Some(SideExit::Up));
        let mut above = origin.enter_side_room(&m, SideExit::Up).unwrap();
        for _ in 0..40 {
            above
                .step_with_buffered_dash_lifecycle(&m, idle, grip, DashInput::default())
                .unwrap();
        }
        for tick in 1..=12 {
            above
                .step_with_buffered_dash_lifecycle(
                    &m,
                    idle,
                    grip,
                    DashInput {
                        pressed: tick == press_tick,
                        held: tick >= press_tick && tick < release_tick,
                    },
                )
                .unwrap();
            if tick < 12 {
                assert_ne!(above.actor.vertical.speed, 0.0);
            }
        }
        assert_eq!(above.actor.vertical.speed == 0.0, should_dash);
    }
}

#[test]
fn fresh_jump_cancels_a_grounded_horizontal_dash_and_uses_its_launch_speed() {
    use strawberry_parity::{climb::ClimbMotion, room_run::GripInput};
    let mut m = dash_refill_room();
    let level = &mut m.root.children[0].children[0];
    level.children.push(Node {
        name: "solids",
        attributes: vec![(
            "innerText",
            Value::Text(format!("{}{}", "\n".repeat(14), "1".repeat(48)).into()),
        )],
        children: vec![],
    });
    let right = RoomInput::from_code(b'2').unwrap();
    let jump_right = RoomInput::from_code(b'3').unwrap();
    for (duck, x_speed, y_speed) in [(false, 260.0, -105.0), (true, 325.0, -52.5)] {
        let mut r = RoomRun::load(&m, "lvl_test", checkpoint(-60, 120)).unwrap();
        r.enable_ordinary_dash();
        let grip = GripInput {
            held: false,
            motion: if duck {
                ClimbMotion::Down
            } else {
                ClimbMotion::Hold
            },
        };
        for age in 0..8 {
            let row = r.step_with_dash(right, grip, age == 0).unwrap();
            assert!(!row.motion.jumped);
        }
        let row = r
            .step_with_dash(jump_right, GripInput::default(), false)
            .unwrap();
        assert!(row.motion.jumped);
        assert_eq!(r.actor.horizontal_speed, x_speed);
        assert_eq!(r.actor.vertical.speed, y_speed);
        assert_eq!(r.collider_height(), 11);
        assert!(r.actor.vertical.axis.position() < 120);
    }
}

#[test]
fn wall_jump_input_lock_expires_during_a_dash() {
    use strawberry_parity::room_run::GripInput;

    let mut m = dash_refill_room();
    let level = &mut m.root.children[0].children[0];
    level.children.push(Node {
        name: "solids",
        attributes: vec![(
            "innerText",
            Value::Text(("0000000000001\n".repeat(20)).into()),
        )],
        children: vec![],
    });
    let jump_right = RoomInput::from_code(b'3').unwrap();
    let right = RoomInput::from_code(b'2').unwrap();
    let left = RoomInput::from_code(b'4').unwrap();
    let grip = GripInput::default();
    let mut r = RoomRun::load(&m, "lvl_test", checkpoint(-4, 100)).unwrap();
    r.enable_ordinary_dash();
    assert!(
        r.step_with_dash(jump_right, grip, false)
            .unwrap()
            .motion
            .jumped
    );
    assert_eq!(r.actor.horizontal_speed, -130.0);

    for age in 0..15 {
        r.step_with_dash(left, grip, age == 0).unwrap();
    }
    assert_eq!(r.actor.horizontal_speed, -160.0);
    r.step_with_dash(right, grip, false).unwrap();
    assert!((r.actor.horizontal_speed + 149.166_64).abs() < 0.000_1);
}

#[test]
fn ordinary_pit_reloads_the_checkpoint_after_the_player_clears_the_bottom() {
    use strawberry_parity::room_run::{GripInput, LifecycleEvent};

    let mut m = map();
    let level = &mut m.root.children[0].children[0];
    level.children[0].attributes[0].1 = Value::Text("0000\n0000\n1100".into());
    level.children.push(Node {
        name: "entities",
        attributes: vec![],
        children: vec![Node {
            name: "player",
            attributes: vec![("x", Value::Byte(8)), ("y", Value::Byte(16))],
            children: vec![],
        }],
    });
    let grip = GripInput::default();
    let idle = RoomInput::from_code(b'0').unwrap();
    let right = RoomInput::from_code(b'2').unwrap();
    let mut actor = checkpoint(-9, 37);
    actor.vertical.speed = 160.0;
    let mut run = RoomRun::load(&m, "lvl_test", actor).unwrap();
    run.enable_ordinary_dash();
    run.enable_spike_respawn(&m).unwrap();
    let (_, mut event) = run.step_with_dash_lifecycle(&m, idle, grip, false).unwrap();
    let mut went_below = false;
    while event == LifecycleEvent::Active {
        assert!(run.actor.vertical.axis.position() <= 55);
        went_below |= run.actor.vertical.axis.position() >= 40;
        let (row, next) = run.step_with_dash_lifecycle(&m, idle, grip, false).unwrap();
        assert!(!row.left_bounds);
        event = next;
    }
    assert!(went_below);
    assert_eq!(event, LifecycleEvent::Died);
    assert!(run.is_fall_respawn());
    assert!(run.actor.vertical.axis.position() > 55);
    assert_eq!(run.actor.vertical.speed, 0.0);

    let mut next = || {
        run.step_with_dash_lifecycle(&m, right, grip, false)
            .unwrap()
            .1
    };
    for _ in 0..66 {
        assert_eq!(next(), LifecycleEvent::Absent);
    }
    assert_eq!(next(), LifecycleEvent::Spawned);
    for _ in 0..35 {
        assert_eq!(next(), LifecycleEvent::Recovering);
    }
    assert_eq!(next(), LifecycleEvent::ControlsReady);
    assert_eq!(next(), LifecycleEvent::Active);
    assert_eq!(run.actor.horizontal.position(), -24);
    assert!(run.actor.horizontal_speed > 0.0);
    assert_eq!(run.actor.vertical.axis.position(), 24);

    for (confirm_at, expected_spawn) in [(4, 36), (19, 51), (39, 67)] {
        let mut run = RoomRun::load(&m, "lvl_test", actor).unwrap();
        run.enable_ordinary_dash();
        run.enable_spike_respawn(&m).unwrap();
        run.confirm_pit_respawn();
        assert!((0..30).any(|_| run
            .step_with_dash_lifecycle(&m, idle, grip, false)
            .unwrap()
            .1
            == LifecycleEvent::Died));
        let mut spawn = None;
        for tick in 1..=67 {
            if tick == confirm_at {
                run.confirm_pit_respawn();
            }
            if run
                .step_with_dash_lifecycle(&m, idle, grip, false)
                .unwrap()
                .1
                == LifecycleEvent::Spawned
            {
                spawn = Some(tick);
                break;
            }
        }
        assert_eq!(spawn, Some(expected_spawn));
    }

    m.root.children[0].children.push(Node {
        name: "level",
        attributes: vec![
            ("name", Value::Text("lvl_below".into())),
            ("x", Value::Short(-32)),
            ("y", Value::Byte(40)),
            ("width", Value::Byte(32)),
            ("height", Value::Byte(32)),
        ],
        children: vec![],
    });
    let mut run = RoomRun::load(&m, "lvl_test", actor).unwrap();
    run.enable_ordinary_dash();
    run.enable_spike_respawn(&m).unwrap();
    let mut outside = false;
    for _ in 0..3 {
        let (row, event) = run.step_with_dash_lifecycle(&m, idle, grip, false).unwrap();
        assert_eq!(event, LifecycleEvent::Active);
        if row.left_bounds {
            outside = true;
            break;
        }
    }
    assert!(outside);
}

#[test]
fn jumping_away_from_an_attached_wall_keeps_stamina_and_forces_the_takeoff_direction() {
    use strawberry_parity::{movement::Direction, room_run::GripInput};

    for (side, column, away, toward) in [
        (1, 12, Direction::Left, Direction::Right),
        (-1, 11, Direction::Right, Direction::Left),
    ] {
        let mut m = dash_refill_room();
        let tile = format!("{}1\n", "0".repeat(column));
        m.root.children[0].children[0].children.push(Node {
            name: "solids",
            attributes: vec![("innerText", Value::Text(tile.repeat(20).into()))],
            children: vec![],
        });
        let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-4 * side, 105)).unwrap();
        run.enable_ordinary_dash();
        let grab = GripInput {
            held: true,
            ..GripInput::default()
        };
        run.step_with_dash(
            RoomInput {
                direction: toward,
                jump_held: false,
            },
            grab,
            false,
        )
        .unwrap();
        assert!(run.attached());
        let stamina = run.stamina();
        let row = run
            .step_with_dash(
                RoomInput {
                    direction: away,
                    jump_held: true,
                },
                grab,
                false,
            )
            .unwrap();
        assert!(row.motion.jumped && !run.attached());
        assert_eq!(run.actor.horizontal_speed, -130.0 * side as f32);
        assert_eq!(run.actor.vertical.speed, -105.0);
        assert_eq!(run.stamina(), stamina);
        assert_eq!(run.actor.horizontal.position(), -6 * side);
        assert_eq!(run.actor.vertical.axis.position(), 103);
        let held = run
            .step_with_dash(
                RoomInput {
                    direction: toward,
                    jump_held: true,
                },
                grab,
                false,
            )
            .unwrap();
        assert!(!held.motion.jumped && !run.attached());
        assert!(run.actor.horizontal_speed * (side as f32) < -100.0);
        assert_eq!(run.actor.vertical.speed, -105.0);
    }
}

#[test]
fn jumping_toward_a_wall_from_a_grab_spends_stamina_only_once() {
    use strawberry_parity::{movement::Direction, room_run::GripInput};

    for (side, column, toward) in [(1, 12, Direction::Right), (-1, 11, Direction::Left)] {
        let mut m = dash_refill_room();
        let tile = format!("{}1\n", "0".repeat(column));
        m.root.children[0].children[0].children.push(Node {
            name: "solids",
            attributes: vec![("innerText", Value::Text(tile.repeat(20).into()))],
            children: vec![],
        });
        let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-4 * side, 105)).unwrap();
        run.enable_ordinary_dash();
        let grab = GripInput {
            held: true,
            ..GripInput::default()
        };
        run.step_with_dash(
            RoomInput {
                direction: toward,
                jump_held: false,
            },
            grab,
            false,
        )
        .unwrap();
        assert!(run.attached());
        let stamina = run.stamina();
        let jump = RoomInput {
            direction: toward,
            jump_held: true,
        };
        let row = run.step_with_dash(jump, grab, false).unwrap();
        assert!(row.motion.jumped && row.motion.blocked_x && !run.attached());
        assert_eq!(run.actor.horizontal.position(), -4 * side);
        assert_eq!(run.actor.vertical.axis.position(), 103);
        assert_eq!(run.actor.vertical.speed, -105.0);
        assert_eq!(run.stamina(), stamina - 27.5);

        run.step_with_dash(jump, GripInput::default(), false)
            .unwrap();
        assert_eq!(run.stamina(), stamina - 27.5);
        assert_eq!(run.actor.vertical.speed, -105.0);
    }
}

#[test]
fn toward_wall_grab_jump_keeps_takeoff_speed_around_a_cleared_corner() {
    use strawberry_parity::room_run::GripInput;

    for (side, column, jump, nonjump) in [(1, 12, b'3', b'2'), (-1, 11, b'5', b'4')] {
        let mut m = dash_refill_room();
        let tile = format!("{}1\n", "0".repeat(column));
        let level = &mut m.root.children[0].children[0];
        level.children.push(Node {
            name: "solids",
            attributes: vec![(
                "innerText",
                Value::Text(format!("{}{}", "\n".repeat(9), tile.repeat(10)).into()),
            )],
            children: vec![],
        });
        let mut actor = checkpoint(-6 * side, 81);
        actor.horizontal_speed = 119.666_47 * side as f32;
        actor.vertical.speed = -75.0;
        let mut run = RoomRun::load(&m, "lvl_test", actor).unwrap();
        run.enable_ordinary_dash();
        let jump = RoomInput::from_code(jump).unwrap();
        let walk = RoomInput::from_code(nonjump).unwrap();
        let grab = GripInput {
            held: true,
            ..GripInput::default()
        };
        let row = run.step_with_dash(jump, grab, false).unwrap();
        assert!(row.motion.jumped && row.motion.blocked_x);
        assert_eq!(run.actor.horizontal.position(), -4 * side);
        assert_eq!(run.actor.horizontal.remainder(), 0.0);
        assert_eq!(run.actor.horizontal_speed, 0.0);
        assert_eq!(run.actor.vertical.speed, -105.0);
        assert_eq!(run.stamina(), 82.5);

        run.step_with_dash(walk, GripInput::default(), false)
            .unwrap();
        assert!((run.actor.horizontal_speed - 150.999_79 * side as f32).abs() < 0.000_1);
    }
}

#[test]
fn fresh_airborne_jump_exits_a_horizontal_dash_at_a_tile_wall() {
    use strawberry_parity::room_run::GripInput;

    for (side, column, aim) in [(1, 12, b'2'), (-1, 11, b'4')] {
        let mut m = dash_refill_room();
        let tile = format!("{}1\n", "0".repeat(column));
        let level = &mut m.root.children[0].children[0];
        level.children.push(Node {
            name: "solids",
            attributes: vec![("innerText", Value::Text(tile.repeat(20).into()))],
            children: vec![],
        });
        let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-28 * side, 100)).unwrap();
        run.enable_ordinary_dash();
        let aim = RoomInput::from_code(aim).unwrap();
        let jump = RoomInput::from_code(b'1').unwrap();
        let grip = GripInput::default();
        assert!((0..13).any(|age| run
            .step_with_dash(aim, grip, age == 0)
            .unwrap()
            .motion
            .blocked_x));
        assert_eq!(run.actor.horizontal.position(), -4 * side);
        assert_eq!(run.actor.horizontal_speed, 0.0);

        let row = run.step_with_dash(jump, grip, false).unwrap();
        assert!(row.motion.jumped && !row.motion.blocked_x);
        assert_eq!(run.actor.horizontal_speed, -130.0 * side as f32);
        assert_eq!(run.actor.vertical.speed, -105.0);
        let row = run.step_with_dash(jump, grip, false).unwrap();
        assert!(!row.motion.jumped);
        assert!((run.actor.horizontal_speed + 119.166_65 * side as f32).abs() < 0.000_1);
    }
}

#[test]
fn climb_fall_block_requires_grab_and_carries_side_riders() {
    use strawberry_parity::{
        climb::ClimbMotion,
        movement::PixelAxis,
        room_run::{GripInput, LifecycleEvent},
    };

    for (enabled, side, grab, release, delay) in [
        (true, 1, true, false, 39),
        (true, -1, true, false, 39),
        (true, 1, true, true, 15),
        (true, 1, false, false, 0),
        (false, 1, true, false, 0),
    ] {
        let mut m = dash_refill_room();
        let level = &mut m.root.children[0].children[0];
        level.children[0].children = vec![Node {
            name: "fallingBlock",
            attributes: vec![
                ("x", Value::Byte(48)),
                ("y", Value::Byte(40)),
                ("width", Value::Byte(32)),
                ("height", Value::Byte(16)),
                ("climbFall", Value::Bool(enabled)),
            ],
            children: vec![],
        }];
        level.children.push(Node {
            name: "solids",
            attributes: vec![(
                "innerText",
                Value::Text(format!("{}{}", "\n".repeat(14), "1".repeat(48)).into()),
            )],
            children: vec![],
        });

        let start_x = if side == 1 { -52 } else { -12 };
        let draw = |run: &RoomRun| run.falling_rectangles().next().unwrap();
        let mut run = RoomRun::load(&m, "lvl_test", checkpoint(start_x, 58)).unwrap();
        run.enable_ordinary_dash();
        run.enable_falling_blocks(&m).unwrap();
        let mut first_shift = None;
        for tick in 0..45 {
            if release && tick == 5 {
                run.actor.horizontal = PixelAxis::new(-84);
                run.actor.horizontal_speed = 0.0;
                run.actor.vertical.axis = PixelAxis::new(108);
                run.actor.vertical.speed = 0.0;
            }
            let grip = GripInput {
                held: grab && (!release || tick < 5),
                motion: ClimbMotion::Hold,
            };
            let code = if release && tick >= 5 {
                b'0'
            } else if side == 1 {
                b'2'
            } else {
                b'4'
            };
            let (_, event) = run
                .step_with_dash_lifecycle(&m, RoomInput::from_code(code).unwrap(), grip, false)
                .unwrap();
            assert_eq!(event, LifecycleEvent::Active);
            let (body, warning) = draw(&run);
            if tick == 0 {
                assert_eq!(warning, enabled && grab);
            }
            if body[1] > 48 {
                first_shift.get_or_insert(tick);
                if grab && !release {
                    assert!(run.attached());
                    assert_eq!(i64::from(run.actor.vertical.axis.position()), body[1] + 10);
                }
            }
        }
        assert_eq!(first_shift, (delay != 0).then_some(delay));
    }
}

#[test]
fn falling_block_carries_a_top_rider_and_stops_on_tile_floor() {
    use strawberry_parity::room_run::{GripInput, LifecycleEvent};

    let mut m = dash_refill_room();
    let level = &mut m.root.children[0].children[0];
    level.children[0].children = vec![
        Node {
            name: "fallingBlock",
            attributes: vec![
                ("x", Value::Byte(48)),
                ("y", Value::Byte(40)),
                ("width", Value::Byte(32)),
                ("height", Value::Byte(16)),
            ],
            children: vec![],
        },
        Node {
            name: "player",
            attributes: vec![("x", Value::Byte(56)), ("y", Value::Byte(40))],
            children: vec![],
        },
        Node {
            name: "spikesDown",
            attributes: vec![
                ("x", Value::Byte(48)),
                ("y", Value::Byte(56)),
                ("width", Value::Byte(32)),
            ],
            children: vec![],
        },
        Node {
            name: "spikesDown",
            attributes: vec![("x", Value::Byte(100)), ("y", Value::Byte(56))],
            children: vec![],
        },
    ];
    level.children.push(Node {
        name: "solids",
        attributes: vec![(
            "innerText",
            Value::Text(format!("{}{}", "\n".repeat(14), "1".repeat(48)).into()),
        )],
        children: vec![],
    });

    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-40, 48)).unwrap();
    run.enable_ordinary_dash();
    run.enable_spike_respawn(&m).unwrap();
    run.enable_falling_blocks(&m).unwrap();
    let idle = RoomInput::from_code(b'0').unwrap();
    let grip = GripInput::default();
    assert_eq!(
        run.falling_rectangles().next(),
        Some(([-48, 48, -16, 64], false))
    );
    for tick in 0..110 {
        let (_, ev) = run.step_with_dash_lifecycle(&m, idle, grip, false).unwrap();
        assert_eq!(ev, LifecycleEvent::Active);
        let (body, warning) = run.falling_rectangles().next().unwrap();
        assert_eq!(i64::from(run.actor.vertical.axis.position()), body[1]);
        assert_eq!(run.actor.vertical.speed, 0.0);
        assert!(run
            .spike_rectangles()
            .any(|r| r == [-48, body[3], -16, body[3] + 3]));
        assert!(run.spike_rectangles().any(|r| r == [4, 64, 12, 67]));
        if tick == 0 || tick == 36 {
            assert!(warning);
            assert_eq!(body[1], 48);
        }
        if tick == 39 {
            assert!(!warning);
            assert_eq!(body[1], 49);
        }
    }
    assert_eq!(
        run.falling_rectangles().next(),
        Some(([-48, 104, -16, 120], false))
    );
}

#[test]
fn spike_reload_confirm_is_ignored_before_the_death_freeze_ends() {
    use strawberry_parity::room_run::{GripInput, LifecycleEvent};

    let m = redirect_map(true);
    let idle = RoomInput::from_code(b'0').unwrap();
    let grip = GripInput::default();
    for (confirm_at, expected_spawn) in [(4, 95), (5, 37), (6, 38), (22, 54)] {
        let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-6, 24)).unwrap();
        run.enable_ordinary_dash();
        run.enable_spike_respawn(&m).unwrap();
        assert_eq!(
            run.step_with_dash_lifecycle(&m, idle, grip, false)
                .unwrap()
                .1,
            LifecycleEvent::Died
        );
        let mut spawn = None;
        for tick in 1..=95 {
            if tick == confirm_at {
                run.confirm_respawn();
            }
            if run
                .step_with_dash_lifecycle(&m, idle, grip, false)
                .unwrap()
                .1
                == LifecycleEvent::Spawned
            {
                spawn = Some(tick);
                break;
            }
        }
        assert_eq!(spawn, Some(expected_spawn));
    }
}

#[test]
fn city_ending_takes_control_only_after_authored_trigger_overlap() {
    use strawberry_parity::room_run::{CityCampfirePhase, GripInput, LifecycleEvent};

    let mut m = dash_refill_room();
    let level = &mut m.root.children[0].children[0];
    level.attributes[0].1 = Value::Text("lvl_end".into());
    level.children[0].children = vec![Node {
        name: "bonfire",
        attributes: vec![("x", Value::Short(144)), ("y", Value::Byte(112))],
        children: vec![],
    }];
    level.children.push(Node {
        name: "solids",
        attributes: vec![(
            "innerText",
            Value::Text(format!("{}{}", "\n".repeat(14), "1".repeat(48)).into()),
        )],
        children: vec![],
    });
    level.children.push(Node {
        name: "triggers",
        attributes: vec![],
        children: vec![Node {
            name: "eventTrigger",
            attributes: vec![
                ("event", Value::Text("end_city".into())),
                ("x", Value::Short(128)),
                ("y", Value::Byte(88)),
                ("width", Value::Byte(64)),
                ("height", Value::Byte(24)),
            ],
            children: vec![],
        }],
    });
    let grip = GripInput::default();
    let right = RoomInput::from_code(b'2').unwrap();
    let jump_left = RoomInput::from_code(b'5').unwrap();
    let mut room = RoomRun::load(&m, "lvl_end", checkpoint(20, 120)).unwrap();
    room.enable_ordinary_dash();
    room.enable_city_ending(&m).unwrap();
    for _ in 0..8 {
        room.step_with_dash_lifecycle(&m, right, grip, false)
            .unwrap();
        assert_eq!(room.city_campfire_phase(), CityCampfirePhase::Exploring);
    }
    room.step_with_dash_lifecycle(&m, right, grip, false)
        .unwrap();
    assert_eq!(room.city_campfire_phase(), CityCampfirePhase::Approach);
    assert_eq!(room.actor.horizontal_speed, 90.0);
    for _ in 0..202 {
        let (row, event) = room
            .step_with_dash_lifecycle(&m, jump_left, grip, true)
            .unwrap();
        assert_eq!(event, LifecycleEvent::Active);
        assert!(!row.motion.jumped && !row.left_bounds);
        assert_eq!(room.actor.vertical.axis.position(), 120);
    }
    assert_eq!(room.city_campfire_phase(), CityCampfirePhase::Approach);
    room.step_with_dash_lifecycle(&m, jump_left, grip, true)
        .unwrap();
    assert_eq!(room.city_campfire_phase(), CityCampfirePhase::Dialogue);
    assert_eq!(
        room.city_campfire_facing(),
        Some(strawberry_parity::movement::Direction::Left)
    );
    assert_eq!(room.actor.horizontal.position(), 86);
    assert_eq!(room.actor.horizontal_speed, 0.0);
    assert!(!room.city_campfire_finish());
    assert!(room.city_campfire_rest_cue());
    assert!(!room.city_campfire_rest_cue());
    let mut sat = false;
    let mut saw_fire = false;
    let mut bird_samples = 0;
    for _ in 0..800 {
        room.step_with_dash_lifecycle(&m, jump_left, grip, true)
            .unwrap();
        let art = room.city_campfire_visual().unwrap();
        assert_eq!(art.fire, [48, 120]);
        saw_fire |= art.fire_age.is_some();
        if let Some((at, age)) = art.bird {
            assert!(saw_fire);
            assert!(matches!(
                art.pose,
                Some(strawberry_parity::room_run::CityCampfirePose::Sleep(_))
            ));
            if age == 1 {
                assert!((at[1] - (-76.87964)).abs() < 0.001);
            }
            if age == 120 {
                assert_eq!(at[1], 108.0);
            }
            bird_samples += 1;
        }
        if room.city_campfire_phase() == CityCampfirePhase::Dialogue {
            sat = true;
            break;
        }
    }
    assert!(sat && saw_fire && bird_samples >= 120);
    assert!((22..=27).contains(&room.actor.horizontal.position()));
    assert_eq!(room.actor.horizontal_speed, 0.0);
    assert!(room.city_campfire_finish());
    for _ in 0..19 {
        room.step_with_dash_lifecycle(&m, jump_left, grip, true)
            .unwrap();
    }
    assert_eq!(room.city_campfire_phase(), CityCampfirePhase::SceneFinished);
}

#[test]
fn indexed_authored_spawns_keep_their_map_order() {
    let m = redirect_map(true);
    assert!(RoomRun::single_spawn(&m, "lvl_test").is_err());
    assert_eq!(RoomRun::spawn_at(&m, "lvl_test", 0).unwrap(), [-28, 24]);
    assert_eq!(RoomRun::spawn_at(&m, "lvl_test", 1).unwrap(), [-13, 24]);
    assert!(RoomRun::spawn_at(&m, "lvl_test", 2).is_err());
}

#[test]
fn old_site_wake_locks_input_before_releasing_ordinary_movement() {
    use strawberry_parity::room_run::{DashInput, GripInput, LifecycleEvent};

    let mut m = map();
    m.root.children[0].children[0].attributes[0].1 = Value::Text("lvl_start".into());
    let mut room = RoomRun::load(&m, "lvl_start", checkpoint(-16, 24)).unwrap();
    room.enable_ordinary_dash();
    room.enable_old_site_wake();
    let right = RoomInput::from_code(b'2').unwrap();
    let grip = GripInput::default();
    for age in 0..190 {
        assert!(room.old_site_wake_frame().is_some());
        if age == 90 {
            assert_eq!(room.old_site_wake_frame(), Some(5));
        }
        let (row, event) = room
            .step_with_buffered_dash_lifecycle(
                &m,
                right,
                grip,
                DashInput {
                    pressed: age == 0,
                    held: true,
                },
            )
            .unwrap();
        assert_eq!(event, LifecycleEvent::Active);
        assert!(row.motion.before_move_grounded && !row.motion.jumped);
        assert_eq!(
            (
                room.actor.horizontal.position(),
                room.actor.vertical.axis.position()
            ),
            (-16, 24)
        );
        assert_eq!(room.actor.horizontal_speed, 0.0);
    }
    assert_eq!(room.old_site_wake_frame(), None);
    room.step_with_buffered_dash_lifecycle(
        &m,
        right,
        grip,
        DashInput {
            pressed: false,
            held: true,
        },
    )
    .unwrap();
    assert!((room.actor.horizontal_speed - 16.666_698).abs() < 0.000_1);
}

#[test]
fn dormant_dream_blocks_are_solid_at_authored_origins() {
    use strawberry_parity::room_run::GripInput;

    let mut m = map();
    let level = &mut m.root.children[0].children[0];
    let block = |x, children| Node {
        name: "dreamBlock",
        attributes: vec![
            ("x", Value::Byte(x)),
            ("y", Value::Byte(4)),
            ("width", Value::Byte(8)),
            ("height", Value::Byte(12)),
        ],
        children,
    };
    level.children.push(Node {
        name: "entities",
        attributes: vec![],
        children: vec![
            block(16, vec![]),
            block(
                24,
                vec![Node {
                    name: "node",
                    attributes: vec![("x", Value::Byte(8)), ("y", Value::Byte(0))],
                    children: vec![],
                }],
            ),
        ],
    });
    let mut room = RoomRun::load(&m, "lvl_test", checkpoint(-24, 24)).unwrap();
    room.enable_ordinary_dash();
    room.enable_dormant_dream_blocks(&m).unwrap();
    assert_eq!(
        room.dormant_dream_rectangles().collect::<Vec<_>>(),
        vec![[-16, 12, -8, 24], [-8, 12, 0, 24]]
    );
    let right = RoomInput::from_code(b'2').unwrap();
    let grip = GripInput::default();
    assert!((0..10).any(|age| room
        .step_with_dash(right, grip, age == 0)
        .unwrap()
        .motion
        .blocked_x));
    assert_eq!(room.actor.horizontal.position(), -20);
    assert_eq!(room.actor.horizontal_speed, 0.0);
}

#[test]
fn dormant_dream_wall_returns_recent_speed_when_the_collider_clears() {
    use strawberry_parity::room_run::GripInput;
    let mut m = dash_refill_room();
    let level = &mut m.root.children[0].children[0];
    level.children[0].children.push(Node {
        name: "dreamBlock",
        attributes: vec![
            ("x", Value::Byte(48)),
            ("y", Value::Byte(8)),
            ("width", Value::Byte(16)),
            ("height", Value::Byte(24)),
        ],
        children: vec![],
    });
    let mut actor = checkpoint(-28, 46);
    actor.horizontal_speed = -90.0;
    actor.vertical.speed = 160.0;
    let mut room = RoomRun::load(&m, "lvl_test", actor).unwrap();
    room.enable_ordinary_dash();
    room.enable_dormant_dream_blocks(&m).unwrap();
    let left = RoomInput::from_code(b'4').unwrap();
    let grip = GripInput::default();
    let first = room.step_with_dash(left, grip, false).unwrap();
    assert!(first.motion.blocked_x);
    assert_eq!(room.actor.horizontal_speed, 0.0);
    for _ in 0..4 {
        room.step_with_dash(left, grip, false).unwrap();
        if room.actor.horizontal.position() < -28 {
            assert_eq!(room.actor.horizontal_speed, -90.0);
            return;
        }
    }
    panic!("actor did not recover its horizontal speed below the block");
}

#[test]
fn unlocked_stationary_dream_dash_passes_the_block_and_refills_on_exit() {
    use strawberry_parity::room_run::GripInput;
    let mut m = dash_refill_room();
    let level = &mut m.root.children[0].children[0];
    level.children[0].children.push(Node {
        name: "dreamBlock",
        attributes: vec![
            ("x", Value::Byte(48)),
            ("y", Value::Byte(8)),
            ("width", Value::Byte(48)),
            ("height", Value::Byte(24)),
        ],
        children: vec![],
    });
    let mut room = RoomRun::load(&m, "lvl_test", checkpoint(-64, 32)).unwrap();
    assert!(room.enable_dream_dash(&m).is_err());
    room.enable_ordinary_dash();
    room.enable_dream_dash(&m).unwrap();
    let right = RoomInput::from_code(b'2').unwrap();
    let grip = GripInput::default();
    let mut entered = false;
    for age in 0..30 {
        let row = room.step_with_dash(right, grip, age == 0).unwrap();
        assert!(!row.motion.blocked_x);
        if room.is_dream_dashing() && !entered {
            entered = true;
            assert_eq!(room.actor.horizontal.position(), -52);
            assert_eq!(room.actor.horizontal_speed, 240.0);
        } else if entered && !room.is_dream_dashing() {
            assert_eq!(room.actor.horizontal.position(), 8);
            assert_eq!(room.actor.horizontal_speed, 240.0);
            let held = room.actor;
            for _ in 0..3 {
                room.step_with_dash(right, grip, false).unwrap();
                assert_eq!(room.actor.horizontal, held.horizontal);
                assert_eq!(room.actor.vertical.axis, held.vertical.axis);
            }
            room.step_with_dash(right, grip, false).unwrap();
            assert!(room.actor.horizontal.position() > held.horizontal.position());
            room.step_with_dash(right, grip, true).unwrap();
            assert_eq!(
                room.actor.horizontal_speed, 0.0,
                "exit restored an aerial charge"
            );
            return;
        }
    }
    panic!("stationary dream dash did not exit and refill");
}

#[test]
fn downward_handoff_preserves_fall_speed_and_respects_the_authored_opt_out() {
    use strawberry_parity::room_run::{GripInput, SideExit};
    let mut m = map();
    let rooms = &mut m.root.children[0].children;
    rooms[0].children.clear();
    rooms.push(Node {
        name: "level",
        attributes: vec![
            ("name", Value::Text("lvl_below".into())),
            ("x", Value::Short(-32)),
            ("y", Value::Byte(40)),
            ("width", Value::Byte(32)),
            ("height", Value::Byte(64)),
        ],
        children: vec![],
    });
    let mut actor = checkpoint(-16, 39);
    actor.vertical.speed = 160.0;
    actor.horizontal = PixelAxis::from_snapshot(-16, 0.25).unwrap();
    let idle = RoomInput::from_code(b'0').unwrap();
    let grip = GripInput::default();
    let mut upper = RoomRun::load(&m, "lvl_test", actor).unwrap();
    upper.enable_ordinary_dash();
    assert_eq!(
        upper.step_with_dash(idle, grip, false).unwrap().side_exit,
        Some(SideExit::Down)
    );
    let mut lower = upper.enter_side_room(&m, SideExit::Down).unwrap();
    let held = RoomInput::from_code(b'3').unwrap();
    for _ in 0..40 {
        let row = lower.step_with_dash(held, grip, true).unwrap();
        assert!(!row.motion.jumped && !row.left_bounds);
        assert!(row.side_exit.is_none());
        assert_eq!(lower.actor.horizontal, PixelAxis::new(-16));
        assert_eq!(lower.actor.vertical.speed, 160.0);
    }
    assert_eq!(lower.actor.vertical.axis, PixelAxis::new(52));
    lower.step_with_dash(held, grip, false).unwrap();
    assert_eq!(lower.actor.vertical.axis.position(), 55);
    assert!(lower.actor.horizontal_speed > 0.0);

    m.root.children[0].children[0]
        .attributes
        .push(("disableDownTransition", Value::Bool(true)));
    let mut blocked = RoomRun::load(&m, "lvl_test", actor).unwrap();
    blocked.enable_ordinary_dash();
    let row = blocked.step_with_dash(idle, grip, false).unwrap();
    assert!(row.left_bounds);
    assert_eq!(row.side_exit, None);
}

#[test]
fn old_site_mirror_locks_control_then_unlocks_dream_dash() {
    use strawberry_parity::room_run::GripInput;
    let mut m = dash_refill_room();
    let level = &mut m.root.children[0].children[0];
    level.children[0].children.push(Node {
        name: "dreammirror",
        attributes: vec![("x", Value::Byte(186)), ("y", Value::Byte(112))],
        children: vec![],
    });
    level.children[0].children.push(Node {
        name: "dreamBlock",
        attributes: vec![
            ("x", Value::Byte(235)),
            ("y", Value::Byte(90)),
            ("width", Value::Byte(24)),
            ("height", Value::Byte(22)),
        ],
        children: vec![],
    });
    let floor = "1".repeat(48);
    level.children.push(Node {
        name: "solids",
        attributes: vec![(
            "innerText",
            Value::Text(format!("{}{floor}", "\n".repeat(14)).into()),
        )],
        children: vec![],
    });
    let mut room = RoomRun::load(&m, "lvl_test", checkpoint(18, 120)).unwrap();
    room.enable_ordinary_dash();
    room.enable_dormant_dream_blocks(&m).unwrap();
    let idle = RoomInput::from_code(b'0').unwrap();
    let right = RoomInput::from_code(b'2').unwrap();
    let grip = GripInput::default();
    for _ in 0..10 {
        room.step_with_dash_lifecycle(&m, idle, grip, false)
            .unwrap();
    }
    assert_eq!(room.dream_mirror_visual(), Some(([90, 120], false)));
    assert!(!room.dream_mirror_cinematic());
    for _ in 0..100 {
        room.step_with_dash_lifecycle(&m, right, grip, false)
            .unwrap();
        if room.dream_mirror_cinematic() {
            break;
        }
    }
    assert!(room.dream_mirror_cinematic());
    let jump_right = RoomInput::from_code(b'3').unwrap();
    let mut released = false;
    for _ in 0..1000 {
        let (row, _) = room
            .step_with_dash_lifecycle(&m, jump_right, grip, true)
            .unwrap();
        assert!(!row.motion.jumped);
        if room.dream_dash_unlocked() {
            released = true;
            break;
        }
    }
    assert!(released);
    assert!(!room.dream_mirror_cinematic());
    assert_eq!(room.dream_mirror_visual(), Some(([90, 120], true)));
    assert_eq!(room.actor.horizontal.position(), 98);
    assert_eq!(room.actor.horizontal_speed, 0.0);
    room.step_with_dash_lifecycle(&m, right, grip, false)
        .unwrap();
    assert!(room.actor.horizontal_speed > 0.0);
    let mut reached_flight = false;
    for age in 0..18 {
        room.step_with_dash_lifecycle(&m, right, grip, age == 0)
            .unwrap();
        reached_flight |= room.is_dream_dashing();
    }
    assert!(reached_flight);
}

#[test]
fn active_node_dream_block_carries_a_top_rider_and_returns() {
    use strawberry_parity::room_run::GripInput;
    let mut m = dash_refill_room();
    let level = &mut m.root.children[0].children[0];
    level.children[0].children.push(Node {
        name: "dreamBlock",
        attributes: vec![
            ("x", Value::Byte(48)),
            ("y", Value::Byte(44)),
            ("width", Value::Byte(24)),
            ("height", Value::Byte(24)),
        ],
        children: vec![Node {
            name: "node",
            attributes: vec![("x", Value::Byte(48)), ("y", Value::Byte(28))],
            children: vec![],
        }],
    });
    let mut room = RoomRun::load(&m, "lvl_test", checkpoint(-36, 52)).unwrap();
    room.enable_ordinary_dash();
    room.enable_dormant_dream_blocks(&m).unwrap();
    let idle = RoomInput::from_code(b'0').unwrap();
    for _ in 0..10 {
        room.step_with_dash_lifecycle(&m, idle, GripInput::default(), false)
            .unwrap();
        assert_eq!(room.actor.vertical.axis.position(), 52);
        assert!(room.active_dream_path_positions().next().is_none());
    }
    room.enable_dream_dash(&m).unwrap();
    for i in 1..=160 {
        room.step_with_dash_lifecycle(&m, idle, GripInput::default(), false)
            .unwrap();
        let top = room.dormant_dream_rectangles().next().unwrap()[1];
        assert_eq!(i64::from(room.actor.vertical.axis.position()), top);
        assert_eq!(room.actor.vertical.speed, 0.0);
        if i == 80 {
            assert_eq!(top, 36);
        } else if i == 160 {
            assert_eq!(top, 52);
        }
    }
}

#[test]
fn the_ordinary_dash_exit_can_still_enter_a_dream_block() {
    use strawberry_parity::{climb::ClimbMotion, room_run::GripInput};
    let mut m = dash_refill_room();
    let level = &mut m.root.children[0].children[0];
    level.children[0].children.push(Node {
        name: "dreamBlock",
        attributes: vec![
            ("x", Value::Byte(48)),
            ("y", Value::Byte(28)),
            ("width", Value::Byte(32)),
            ("height", Value::Byte(13)),
        ],
        children: vec![],
    });
    let mut room = RoomRun::load(&m, "lvl_test", checkpoint(-32, 100)).unwrap();
    room.enable_ordinary_dash();
    room.enable_dream_dash(&m).unwrap();
    let idle = RoomInput::from_code(b'0').unwrap();
    let aim = GripInput {
        held: false,
        motion: ClimbMotion::Up,
    };
    for age in 0..14 {
        room.step_with_dash(idle, aim, age == 0).unwrap();
        assert!(!room.is_dream_dashing());
    }
    assert_eq!(room.actor.vertical.axis.position(), 60);
    room.step_with_dash(idle, aim, false).unwrap();
    assert!(room.is_dream_dashing());
    assert_eq!(room.actor.vertical.axis.position(), 60);
    assert_eq!(room.actor.vertical.speed, -240.0);
}

#[test]
fn old_site_introduction_waits_on_ground_and_accepts_authored_cues_once() {
    use strawberry_parity::room_run::{GripInput, LifecycleEvent};
    let mut m = map();
    let level = &mut m.root.children[0].children[0];
    level.attributes[0].1 = Value::Text("lvl_3".into());
    level.children.push(Node {
        name: "entities",
        attributes: vec![],
        children: vec![
            Node {
                name: "darkChaser",
                attributes: vec![("x", Value::Byte(8)), ("y", Value::Byte(16))],
                children: vec![],
            },
            Node {
                name: "player",
                attributes: vec![("x", Value::Byte(16)), ("y", Value::Byte(16))],
                children: vec![],
            },
        ],
    });
    let grip = GripInput::default();
    let idle = RoomInput::from_code(b'0').unwrap();
    let right = RoomInput::from_code(b'2').unwrap();
    let mut room = RoomRun::load(&m, "lvl_3", checkpoint(-16, 24)).unwrap();
    room.enable_ordinary_dash();
    room.enable_old_site_story(&m).unwrap();
    assert!(!room.badeline_intro_active());
    room.step_with_dash_lifecycle(&m, idle, grip, false)
        .unwrap();
    assert!(room.badeline_intro_active());
    for _ in 0..60 {
        room.step_with_dash_lifecycle(&m, right, grip, true)
            .unwrap();
        assert_eq!(room.actor.horizontal.position(), -16);
    }
    assert!(room.badeline_dialogue_ready());
    assert_eq!(room.badeline_intro_cue(2), None);
    assert_eq!(room.badeline_intro_cue(0), Some(72));
    assert_eq!(room.badeline_intro_cue(1), Some(132));
    for _ in 0..72 {
        room.step_with_dash_lifecycle(&m, idle, grip, false)
            .unwrap();
    }
    assert_eq!(room.badeline_intro_visual(), Some(([-16, 0], false)));
    assert_eq!(room.badeline_intro_cue(2), Some(12));
    assert_eq!(room.badeline_intro_visual(), Some(([-16, 0], true)));
    assert_eq!(room.badeline_intro_cue(3), Some(0));
    assert!(room.badeline_intro_finish());
    assert!(!room.badeline_intro_finish());
    room.step_with_dash_lifecycle(&m, right, grip, false)
        .unwrap();
    assert!(room.actor.horizontal_speed > 0.0);
    let caught = (0..160).any(|_| {
        room.step_with_dash_lifecycle(&m, idle, grip, false)
            .unwrap()
            .1
            == LifecycleEvent::Died
    });
    assert!(caught && room.is_badeline_respawn());
    for _ in 0..95 {
        room.step_with_dash_lifecycle(&m, idle, grip, false)
            .unwrap();
    }
    assert_eq!(room.actor.horizontal.position(), -16);
    assert!(!room.badeline_intro_active());
    assert!(!room.is_badeline_respawn());
}

#[test]
fn straight_up_dash_wall_bounce_launches_away_with_a_held_rise() {
    use strawberry_parity::{
        climb::ClimbMotion,
        room_run::{DashInput, GripInput},
    };
    for (side, column, jump, distance) in [(1, 12, b'5', 8), (-1, 11, b'3', 8), (1, 12, b'5', 10)] {
        let mut m = dash_refill_room();
        let tile = format!("{}1\n", "0".repeat(column));
        m.root.children[0].children[0].children.push(Node {
            name: "solids",
            attributes: vec![("innerText", Value::Text(tile.repeat(20).into()))],
            children: vec![],
        });
        let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-distance * side, 100)).unwrap();
        run.enable_ordinary_dash();
        let idle = RoomInput::from_code(b'0').unwrap();
        let up = GripInput {
            held: false,
            motion: ClimbMotion::Up,
        };
        for frame in 0..7 {
            let input = DashInput {
                pressed: frame == 0,
                held: true,
            };
            run.step_with_buffered_dash_lifecycle(&m, idle, up, input)
                .unwrap();
        }
        let jump = RoomInput::from_code(jump).unwrap();
        let row = run
            .step_with_dash(jump, GripInput::default(), false)
            .unwrap();
        if distance == 8 {
            assert!(row.motion.jumped && !row.motion.blocked_x);
            assert_eq!(run.actor.horizontal_speed, -170.0 * side as f32);
            assert_eq!(run.actor.vertical.speed, -160.0);
            let held = run
                .step_with_dash(jump, GripInput::default(), false)
                .unwrap();
            assert!(!held.motion.jumped);
            assert_eq!(run.actor.vertical.speed, -160.0);
        } else {
            assert!(!row.motion.jumped);
        }
    }
}

#[test]
fn upward_wall_probe_shortens_only_for_facing_spikes_and_still_uses_nearby_wall() {
    use strawberry_parity::{
        climb::ClimbMotion,
        room_run::{DashInput, GripInput},
    };

    for (spikes, spike_x, distance, bounced) in [
        ("spikesLeft", 96, 6, true),
        ("spikesLeft", 96, 8, false),
        ("spikesRight", 93, 8, true),
    ] {
        let mut m = dash_refill_room();
        let tile = format!("{}1\n", "0".repeat(12));
        let level = &mut m.root.children[0].children[0];
        level.children.push(Node {
            name: "solids",
            attributes: vec![("innerText", Value::Text(tile.repeat(20).into()))],
            children: vec![],
        });
        level.children[0].children.extend([
            Node {
                name: "player",
                attributes: vec![("x", Value::Byte(80)), ("y", Value::Byte(128))],
                children: vec![],
            },
            Node {
                name: spikes,
                // The strip intersects only the bottom of the standing
                // body at probe time, below the smaller damage area.
                attributes: vec![("x", Value::Byte(spike_x)), ("y", Value::Byte(81))],
                children: vec![],
            },
        ]);
        let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-distance, 125)).unwrap();
        run.enable_spike_respawn(&m).unwrap();
        assert_eq!(run.spike_rectangles().count(), 1);
        run.enable_ordinary_dash();
        let idle = RoomInput::from_code(b'0').unwrap();
        for frame in 0..7 {
            run.step_with_buffered_dash_lifecycle(
                &m,
                idle,
                GripInput {
                    held: false,
                    motion: ClimbMotion::Up,
                },
                DashInput {
                    pressed: frame == 0,
                    held: true,
                },
            )
            .unwrap();
        }
        run.actor.vertical.axis = PixelAxis::new(90);
        let row = run
            .step_with_dash(
                RoomInput::from_code(b'5').unwrap(),
                GripInput::default(),
                false,
            )
            .unwrap();
        assert_eq!(
            row.motion.jumped, bounced,
            "{spikes} at distance {distance}"
        );
        if bounced {
            assert_eq!(run.actor.horizontal_speed, -170.0);
            assert_eq!(run.actor.vertical.speed, -160.0);
        }
    }
}

#[test]
fn resort_button_requires_a_down_dash_then_locks_control_and_carries_its_rider() {
    use strawberry_parity::{
        climb::ClimbMotion,
        locomotion::CollisionProbe,
        movement::Direction,
        room_run::{ClutterColor, DashInput, GripInput},
    };

    let mut m = map();
    let room = &mut m.root.children[0].children[0];
    room.attributes
        .retain(|(k, _)| *k != "width" && *k != "height");
    room.attributes
        .extend([("width", Value::Int(112)), ("height", Value::Int(120))]);
    room.children = vec![
        Node {
            name: "solids",
            attributes: vec![("innerText", Value::Text("".into()))],
            children: vec![],
        },
        Node {
            name: "entities",
            attributes: vec![],
            children: vec![
                Node {
                    name: "colorSwitch",
                    attributes: vec![
                        ("x", Value::Byte(16)),
                        ("y", Value::Byte(48)),
                        ("type", Value::Text("yellow".into())),
                    ],
                    children: vec![],
                },
                Node {
                    name: "yellowBlocks",
                    attributes: vec![
                        ("x", Value::Byte(64)),
                        ("y", Value::Byte(48)),
                        ("width", Value::Byte(16)),
                        ("height", Value::Byte(16)),
                    ],
                    children: vec![],
                },
            ],
        },
    ];

    let load = |y| {
        let mut r = RoomRun::load(&m, "lvl_test", checkpoint(0, y)).unwrap();
        r.enable_ordinary_dash();
        r.enable_buffered_jump();
        r.enable_resort_locks(&m).unwrap();
        r
    };
    let clear = |r: &RoomRun| !r.collision.blocks_standing(CollisionProbe::Up, 68, 60);
    let mut walk = load(56);
    for _ in 0..28 {
        walk.step_with_buffered_dash_lifecycle(
            &m,
            RoomInput {
                direction: Direction::Neutral,
                jump_held: false,
            },
            GripInput::default(),
            DashInput::default(),
        )
        .unwrap();
        assert!(!walk.resort_clutter_press_locked());
        assert!(!clear(&walk));
    }
    assert_eq!(walk.actor.vertical.axis.position(), 60);

    let mut r = load(22);
    for t in 1..=117 {
        let direction = if t >= 20 {
            Direction::Right
        } else {
            Direction::Neutral
        };
        let grip = GripInput {
            held: false,
            motion: if t <= 14 {
                ClimbMotion::Down
            } else {
                ClimbMotion::Hold
            },
        };
        r.step_with_buffered_dash_lifecycle(
            &m,
            RoomInput {
                direction,
                jump_held: false,
            },
            grip,
            DashInput {
                pressed: t == 1,
                held: t <= 14,
            },
        )
        .unwrap();
        assert_eq!(clear(&r), t >= 13);
        assert_eq!(r.resort_clutter_press_locked(), (13..116).contains(&t));
        if (13..=25).contains(&t) {
            assert_eq!(r.actor.vertical.axis.position(), 57);
            assert_eq!(r.actor.vertical.speed, 240.0);
        }
        if (34..=116).contains(&t) {
            assert_eq!(r.actor.horizontal.position(), -1);
            assert_eq!(r.actor.horizontal_speed, 0.0);
            assert_eq!(r.actor.vertical.axis.position(), 68);
        }
    }
    assert!(r.actor.horizontal_speed > 0.0);
    assert_eq!(
        r.resort_clutter_markers().next(),
        Some(([-16, 68, 16, 84], ClutterColor::Yellow))
    );
}

#[test]
fn descending_into_a_shallow_room_stops_at_its_floor() {
    use strawberry_parity::room_run::{GripInput, SideExit};
    let mut m = map();
    let rooms = &mut m.root.children[0].children;
    rooms[0].children.clear();
    rooms.push(Node {
        name: "level",
        attributes: vec![
            ("name", Value::Text("lvl_shallow".into())),
            ("x", Value::Short(-32)),
            ("y", Value::Byte(40)),
            ("width", Value::Byte(32)),
            ("height", Value::Byte(64)),
        ],
        children: vec![Node {
            name: "solids",
            attributes: vec![("innerText", Value::Text("0000\n1111".into()))],
            children: Vec::new(),
        }],
    });
    let mut actor = checkpoint(-16, 39);
    actor.vertical.speed = 160.0;
    let idle = RoomInput::from_code(b'0').unwrap();
    let grip = GripInput::default();
    let mut upper = RoomRun::load(&m, "lvl_test", actor).unwrap();
    upper.enable_ordinary_dash();
    let row = upper.step_with_dash(idle, grip, false).unwrap();
    assert_eq!(row.side_exit, Some(SideExit::Down));
    let mut lower = upper.enter_side_room(&m, SideExit::Down).unwrap();
    for _ in 0..40 {
        let row = lower.step_with_dash(idle, grip, false).unwrap();
        assert!(!row.left_bounds);
        assert!(lower.actor.vertical.axis.position() <= 48);
    }
    assert_eq!(lower.actor.vertical.axis.position(), 48);
    lower.step_with_dash(idle, grip, false).unwrap();
    assert_eq!(lower.actor.vertical.axis.position(), 48);
    assert_eq!(lower.actor.vertical.speed, 0.0);
}

#[test]
fn resort_downward_dead_end_respawns_without_abort_and_the_gap_still_exits() {
    use strawberry_parity::room_run::{DashInput, GripInput, LifecycleEvent, SideExit};
    let mut m = map();
    let rooms = &mut m.root.children[0].children;
    let room = &mut rooms[0];
    room.attributes
        .retain(|(k, _)| *k != "name" && *k != "height");
    room.attributes.extend([
        ("name", Value::Text("lvl_08-d".into())),
        ("height", Value::Int(184)),
    ]);
    room.children = vec![Node {
        name: "entities",
        attributes: Vec::new(),
        children: vec![Node {
            name: "player",
            attributes: vec![("x", Value::Byte(16)), ("y", Value::Byte(120))],
            children: Vec::new(),
        }],
    }];
    rooms.push(Node {
        name: "level",
        attributes: vec![
            ("name", Value::Text("lvl_08-c".into())),
            ("x", Value::Short(-32)),
            ("y", Value::Int(192)),
            ("width", Value::Byte(32)),
            ("height", Value::Byte(64)),
        ],
        children: vec![Node {
            name: "solids",
            attributes: vec![("innerText", Value::Text("0110".into()))],
            children: Vec::new(),
        }],
    });

    let fall = |x| {
        let mut actor = checkpoint(x, 187);
        actor.vertical.speed = 160.0;
        let mut r = RoomRun::load(&m, "lvl_08-d", actor).unwrap();
        r.enable_ordinary_dash();
        r.enable_resort_locks(&m).unwrap();
        r
    };
    let idle = RoomInput::from_code(b'0').unwrap();
    let mut blocked = fall(-16);
    let (row, event) = blocked
        .step_with_buffered_dash_lifecycle(&m, idle, GripInput::default(), DashInput::default())
        .unwrap();
    assert_eq!(row.side_exit, None);
    assert!(!row.left_bounds);
    assert_eq!(event, LifecycleEvent::Died);
    assert!(blocked.is_fall_respawn());

    let mut in_gap = fall(-28);
    let row = in_gap
        .step_with_dash(idle, GripInput::default(), false)
        .unwrap();
    assert_eq!(row.side_exit, Some(SideExit::Down));
    assert_eq!(
        in_gap.enter_side_room(&m, SideExit::Down).unwrap().name,
        "lvl_08-c"
    );
}

#[test]
fn resort_dust_checks_the_hurtbox_not_the_feet_of_the_movement_box() {
    use strawberry_parity::room_run::{GripInput, LifecycleEvent};
    let mut m = map();
    let room = &mut m.root.children[0].children[0];
    room.children = vec![Node {
        name: "entities",
        attributes: Vec::new(),
        children: vec![
            Node {
                name: "player",
                attributes: vec![("x", Value::Byte(8)), ("y", Value::Byte(8))],
                children: Vec::new(),
            },
            Node {
                name: "spinner",
                attributes: vec![("x", Value::Byte(16)), ("y", Value::Byte(24))],
                children: Vec::new(),
            },
        ],
    }];
    for (feet, expected) in [(27, LifecycleEvent::Active), (29, LifecycleEvent::Died)] {
        let mut r = RoomRun::load(&m, "lvl_test", checkpoint(-16, feet)).unwrap();
        r.enable_ordinary_dash();
        r.enable_resort_locks(&m).unwrap();
        let (_, event) = r
            .step_with_buffered_dash_lifecycle(
                &m,
                RoomInput::from_code(b'0').unwrap(),
                GripInput::default(),
                Default::default(),
            )
            .unwrap();
        assert_eq!(event, expected);
    }
}

fn resort_ending_map() -> Map<'static> {
    let mut m = map();
    let room = &mut m.root.children[0].children[0];
    room.attributes
        .retain(|(key, _)| !matches!(*key, "name" | "width" | "height"));
    room.attributes
        .push(("name", Value::Text("lvl_roof07".into())));
    room.attributes.push(("width", Value::Byte(240)));
    room.attributes.push(("height", Value::Byte(120)));
    room.children = vec![Node {
        name: "entities",
        attributes: vec![],
        children: vec![Node {
            name: "resortRoofEnding",
            attributes: vec![
                ("x", Value::Byte(48)),
                ("y", Value::Byte(24)),
                ("width", Value::Byte(160)),
            ],
            children: vec![],
        }],
    }];

    let empty = "0".repeat(30) + "\n";
    let ledge = "1".repeat(26) + &"0".repeat(4) + "\n";
    room.children.push(Node {
        name: "solids",
        attributes: vec![(
            "innerText",
            Value::Text((empty.repeat(12) + &ledge + &"1".repeat(30)).into()),
        )],
        children: vec![],
    });

    m
}

#[test]
fn resort_ending_waits_for_the_timed_side_handoff() {
    use strawberry_parity::room_run::{
        DashButtons, DashInput, GripInput, LifecycleEvent, SideExit,
    };

    let mut m = resort_ending_map();
    m.root.children[0].children.insert(
        0,
        Node {
            name: "level",
            attributes: vec![
                ("name", Value::Text("lvl_arrival".into())),
                ("x", Value::Int(-64)),
                ("y", Value::Byte(8)),
                ("width", Value::Byte(32)),
                ("height", Value::Byte(120)),
            ],
            children: vec![Node {
                name: "solids",
                attributes: vec![("innerText", Value::Text("0000\n0000\n0000\n1111".into()))],
                children: vec![],
            }],
        },
    );
    let right = RoomInput::from_code(b'2').unwrap();
    let oppose = RoomInput::from_code(b'5').unwrap();
    let mut source = RoomRun::load(&m, "lvl_arrival", checkpoint(-46, 32)).unwrap();
    source.enable_resort_locks(&m).unwrap();
    source.enable_ordinary_dash();
    source.enable_timed_side_handoffs();

    let exit = (0..15)
        .find_map(|i| {
            source
                .step_with_dash(right, GripInput::default(), i == 0)
                .unwrap()
                .side_exit
        })
        .unwrap();
    assert_eq!(exit, SideExit::Right);
    let mut roof = source.enter_side_room(&m, exit).unwrap();
    assert_eq!(roof.name, "lvl_roof07");
    assert_eq!(roof.actor.horizontal.position(), -34);
    assert_eq!(roof.actor.horizontal_speed, 240.0);

    for tick in 1..=40 {
        let (row, event) = roof
            .step_with_dash_buttons_lifecycle(
                &m,
                oppose,
                GripInput::default(),
                DashButtons {
                    ordinary: DashInput {
                        pressed: tick == 1,
                        held: true,
                    },
                    crouch: DashInput::default(),
                },
            )
            .unwrap();
        assert_eq!(event, LifecycleEvent::Active);
        assert!(row.side_exit.is_none());
        assert!(!row.motion.jumped);
        assert_eq!(roof.actor.horizontal.position(), (-34 + tick).min(-28));
        assert_eq!(roof.actor.vertical.axis.position(), 32);
        assert_eq!(roof.actor.horizontal_speed, 240.0);
    }

    roof.step_with_dash_buttons_lifecycle(&m, oppose, GripInput::default(), DashButtons::default())
        .unwrap();
    assert!(roof.resort_ending_approach_active());
    assert!(roof.actor.horizontal.position() > -28);
    assert!(roof.actor.horizontal_speed < 240.0);
    assert_eq!(roof.actor.vertical.axis.position(), 32);
}

#[test]
fn resort_ending_crosses_the_roof_and_lands_below_only_after_dialogue() {
    use strawberry_parity::room_run::GripInput;

    let m = resort_ending_map();
    let mut run = RoomRun::load(&m, "lvl_roof07", checkpoint(-8, 32)).unwrap();
    run.enable_resort_locks(&m).unwrap();
    let mut frames = 0;
    while run.resort_ending_approach_active() {
        let (row, _) = run
            .step_with_lifecycle(
                &m,
                RoomInput::from_code(b'5').unwrap(), // Oppose the run and hold jump.
                GripInput::default(),
            )
            .unwrap();
        assert_eq!(run.actor.vertical.axis.position(), 32);
        assert!(!row.motion.jumped);
        assert!(!row.motion.blocked_x);
        frames += 1;
        assert!(frames < 120);
    }
    assert!(frames > 90);
    assert!(run.actor.horizontal.position().abs_diff(144) <= 2);
    assert_eq!(run.actor.horizontal_speed, 0.0);

    let step = |run: &mut RoomRun| {
        let (row, event) = run
            .step_with_lifecycle(
                &m,
                RoomInput::from_code(b'5').unwrap(),
                GripInput::default(),
            )
            .unwrap();
        assert_eq!(event, strawberry_parity::room_run::LifecycleEvent::Active);
        assert!(row.side_exit.is_none());
        row
    };
    for _ in 0..150 {
        step(&mut run);
    }
    assert!(run.resort_ending_dialogue());
    assert_eq!(run.actor.vertical.axis.position(), 32);
    assert_eq!(run.resort_ending_cue(0), Some(18));
    for _ in 0..18 {
        step(&mut run);
    }
    assert!(run.resort_ending_dialogue_finish());

    let mut rose = false;
    let mut crossed_roof = false;
    let mut landed = false;
    for _ in 0..350 {
        let row = step(&mut run);
        let y = run.actor.vertical.axis.position();
        rose |= y < 30;
        crossed_roof |= y > 34;
        if run.resort_ending_on_lower_floor() {
            assert!(row.motion.blocked_y);
            assert_eq!(y, 104);
            landed = true;
            break;
        }
    }
    assert!(rose && crossed_roof && landed);
    let landed_x = run.actor.horizontal.position();
    assert!(!run.resort_farewell_dialogue());
    assert!(!run.resort_farewell_cue(0));
    assert!(!run.resort_farewell_finish());
    for _ in 0..45 {
        step(&mut run);
    }
    assert!(run.resort_farewell_dialogue());
    assert!(!run.resort_ending_dialogue());
    assert_eq!(run.actor.horizontal.position(), landed_x);
    assert!(!run.resort_farewell_cue(1));
    assert!(!run.resort_farewell_finish());
    assert!(run.resort_farewell_cue(0));
    assert!(!run.resort_farewell_cue(0));
    let mut cue_ticks = 0;
    while run.resort_farewell_turn_active() {
        step(&mut run);
        assert_eq!(run.actor.vertical.axis.position(), 104);
        cue_ticks += 1;
        assert!(cue_ticks <= 60);
    }
    assert!(cue_ticks >= 24);
    let displacement = landed_x - run.actor.horizontal.position();
    assert!((11..=14).contains(&displacement), "{displacement}");
    assert_eq!(run.actor.horizontal_speed, 0.0);
    assert!(!run.resort_ending_at_preview_boundary());
    assert!(run.resort_farewell_finish());
    assert_eq!(run.resort_exit_wipe_age(), Some(0));
    assert!(!run.resort_ending_at_preview_boundary());
    assert!(!run.resort_farewell_dialogue());
    assert!(!run.resort_farewell_finish());
    let farewell_x = run.actor.horizontal.position();
    for _ in 0..44 {
        step(&mut run);
        assert!(!run.resort_ending_exit_running());
        assert_eq!(run.actor.horizontal.position(), farewell_x);
    }
    step(&mut run);
    assert!(run.resort_ending_exit_running());
    let mut ran = false;
    let mut fell = false;
    for _ in 0..100 {
        let row = step(&mut run);
        assert!(!row.motion.jumped);
        ran |= run.actor.horizontal_speed == 90.0;
        fell |= run.actor.vertical.speed > 0.0;
        if run.resort_ending_at_preview_boundary() {
            break;
        }
    }
    assert!(ran && fell && run.resort_ending_at_preview_boundary());
    assert_eq!(
        run.resort_exit_wipe_age(),
        Some(RoomRun::RESORT_EXIT_WIPE_TICKS)
    );
    assert_eq!(run.actor.vertical.axis.position(), 112);
    assert!(
        run.actor
            .horizontal
            .position()
            .abs_diff(run.bounds.right - 5)
            <= 2
    );
    assert_eq!(run.actor.horizontal_speed, 0.0);
}

#[test]
fn crouch_dash_enters_in_air_without_turning_horizontal_aim_downward() {
    use strawberry_parity::room_run::{DashButtons, DashInput, GripInput, LifecycleEvent};

    let m = redirect_map(true);
    let mut room = RoomRun::load(&m, "lvl_test", checkpoint(-20, 15)).unwrap();
    room.enable_ordinary_dash();
    let left = RoomInput::from_code(b'4').unwrap();
    for age in 0..5 {
        let (_, phase) = room
            .step_with_dash_buttons_lifecycle(
                &m,
                left,
                GripInput::default(),
                DashButtons {
                    crouch: DashInput {
                        pressed: age == 0,
                        held: true,
                    },
                    ..DashButtons::default()
                },
            )
            .unwrap();
        assert_eq!(phase, LifecycleEvent::Active);
        assert_eq!(room.collider_height(), 6);
        assert_eq!(room.actor.vertical.axis.position(), 15);
        assert_eq!(
            room.actor.horizontal.position(),
            if age == 4 { -24 } else { -20 }
        );
    }
}

#[test]
fn straight_up_dash_corrects_a_ceiling_corner_without_losing_burst() {
    use strawberry_parity::{climb::ClimbMotion, room_run::GripInput};

    let mut m = map();
    let room = &mut m.root.children[0].children[0];
    room.attributes[1].1 = Value::Short(-96);
    room.attributes[3].1 = Value::Byte(128);
    room.attributes[4].1 = Value::Byte(128);
    room.children[0].attributes[0].1 =
        Value::Text(format!("{}0000001000000000", "\n".repeat(7)).into());
    let aim = GripInput {
        held: false,
        motion: ClimbMotion::Up,
    };
    let idle = RoomInput::from_code(b'0').unwrap();
    // The tile spans x=-48 to -40 and ends at y=72. x=-46
    // needs a six-pixel shift and cannot be corrected.
    for (x, expected_x, expected_y, speed) in [
        (-50, -52, 82, -240.0),
        (-46, -46, 83, 0.0),
        (-38, -36, 82, -240.0),
    ] {
        let mut run = RoomRun::load(&m, "lvl_test", checkpoint(x, 85)).unwrap();
        run.enable_ordinary_dash();
        for update in 0..5 {
            run.step_with_dash(idle, aim, update == 0).unwrap();
        }
        // Only the first blocked pixel is corrected; unused movement is
        // discarded, so motion resumes at full speed on the next update.
        assert_eq!(run.actor.horizontal.position(), expected_x);
        assert_eq!(run.actor.vertical.axis.position(), expected_y);
        assert_eq!(run.actor.vertical.speed, speed);
        if speed != 0.0 {
            run.step_with_dash(idle, aim, false).unwrap();
            assert_eq!(run.actor.vertical.axis.position(), 78);
        }
    }
}

#[test]
fn resort_suite_releases_its_ceiling_only_after_the_authored_cue() {
    use strawberry_parity::room_run::GripInput;
    let mut m = dash_block_room(true, false);
    let room = &mut m.root.children[0].children[0];
    room.attributes[0].1 = Value::Text("lvl_00-d".into());
    mark_dash_block_persistent(room, true);
    room.children[1].children.push(Node {
        name: "npc",
        attributes: vec![
            ("npc", Value::Text("oshiro_03_suite".into())),
            ("x", Value::Byte(88)),
            ("y", Value::Byte(112)),
        ],
        children: vec![],
    });
    let mut run = RoomRun::load(&m, "lvl_00-d", checkpoint(24, 120)).unwrap();
    run.enable_resort_locks(&m).unwrap();
    run.enable_dash_blocks(&m).unwrap();
    assert!(run.resort_suite_locked());
    assert!(!run.resort_suite_dialogue());
    assert!(!run.resort_suite_cue(2));
    assert!(!run.resort_suite_finish());
    let left = RoomInput::from_code(b'4').unwrap();
    for _ in 0..25 {
        run.step_with_lifecycle(&m, left, GripInput::default())
            .unwrap();
    }
    assert!(run.resort_suite_dialogue());
    assert_eq!(run.actor.horizontal.position(), 24);
    assert!(!run.resort_suite_cue(0));
    for id in [3, 0, 1, 6, 4, 5] {
        assert!(run.resort_suite_cue(id));
        assert_eq!(run.dash_block_rectangles().count(), 1);
    }
    assert!(run.resort_suite_cue(2));
    assert_eq!(run.dash_block_rectangles().count(), 0);
    assert!(!run.resort_suite_cue(2));
    assert!(run.resort_suite_finish());
    assert!(!run.resort_suite_locked());
    run.enable_dash_blocks(&m).unwrap();
    assert_eq!(run.dash_block_rectangles().count(), 0);
}

#[test]
fn crouch_and_ordinary_dash_share_one_airborne_charge() {
    use strawberry_parity::room_run::{DashButtons, DashInput, GripInput, LifecycleEvent};

    let mut m = map();
    let level = &mut m.root.children[0].children[0];
    level.attributes[3].1 = Value::Short(256);
    level.attributes[4].1 = Value::Short(256);
    level.children[0].attributes[0].1 =
        Value::Text(format!("{}{}", "\n".repeat(31), "1".repeat(32)).into());

    let right = RoomInput::from_code(b'2').unwrap();
    let left = RoomInput::from_code(b'4').unwrap();
    let neutral = RoomInput::from_code(b'0').unwrap();
    let grip = GripInput::default();
    let pressed = DashInput {
        pressed: true,
        held: true,
    };
    let buttons = |crouch| {
        if crouch {
            DashButtons {
                crouch: pressed,
                ..DashButtons::default()
            }
        } else {
            DashButtons {
                ordinary: pressed,
                ..DashButtons::default()
            }
        }
    };
    for first_is_crouched in [true, false] {
        let mut run = RoomRun::load(&m, "lvl_test", checkpoint(0, 100)).unwrap();
        run.enable_ordinary_dash();
        for update in 0..15 {
            let dash = if update == 0 {
                buttons(first_is_crouched)
            } else {
                DashButtons::default()
            };
            let (_, event) = run
                .step_with_dash_buttons_lifecycle(&m, right, grip, dash)
                .unwrap();
            assert_eq!(event, LifecycleEvent::Active);
        }
        let x = run.actor.horizontal.position();
        assert!(x > 0);
        let other_button = buttons(!first_is_crouched);
        run.step_with_dash_buttons_lifecycle(&m, left, grip, other_button)
            .unwrap();
        assert!(run.actor.horizontal.position() > x);
        assert!(run.actor.horizontal_speed > 0.0);

        for _ in 0..150 {
            run.step_with_dash_buttons_lifecycle(&m, neutral, grip, DashButtons::default())
                .unwrap();
        }
        let x = run.actor.horizontal.position();
        for update in 0..5 {
            run.step_with_dash_buttons_lifecycle(
                &m,
                left,
                grip,
                if update == 0 {
                    other_button
                } else {
                    DashButtons::default()
                },
            )
            .unwrap();
        }
        assert_eq!(run.actor.horizontal.position(), x - 4);
    }
}

#[test]
fn green_booster_releases_on_press_or_timeout_and_retains_air_dash() {
    use strawberry_parity::{
        climb::ClimbMotion,
        room_run::{DashInput, GripInput},
    };
    let mut m = map();
    let room = &mut m.root.children[0].children[0];
    room.attributes[1].1 = Value::Short(-96);
    room.attributes[2].1 = Value::Byte(0);
    room.attributes[3].1 = Value::Byte(192);
    room.attributes[4].1 = Value::Byte(192);
    room.children[0].attributes[0].1 = Value::Text("0".into());
    let booster = |x, red| Node {
        name: "booster",
        attributes: vec![
            ("x", Value::Byte(x)),
            ("y", Value::Byte(100)),
            ("red", Value::Bool(red)),
        ],
        children: vec![],
    };
    room.children.push(Node {
        name: "entities",
        attributes: vec![],
        children: vec![booster(96, false), booster(128, true)],
    });

    for (edge, release, first_move) in [(Some(7), 7, 11), (None, 17, 22)] {
        let mut run = RoomRun::load(&m, "lvl_test", checkpoint(0, 105)).unwrap();
        run.enable_ordinary_dash();
        assert_eq!(run.green_booster_markers().count(), 1);
        let input = RoomInput::from_code(b'0').unwrap();
        let grip = GripInput {
            held: false,
            motion: ClimbMotion::Up,
        };
        let y = |r: &RoomRun| {
            let axis = r.actor.vertical.axis;
            axis.position() as f32 + axis.remainder()
        };
        for frame in 0..36 {
            let press = edge == Some(frame);
            run.step_with_buffered_dash_lifecycle(
                &m,
                input,
                grip,
                DashInput {
                    pressed: press,
                    held: press,
                },
            )
            .unwrap();
            assert_eq!(run.green_booster_markers().count(), 0);
            if (1..release).contains(&frame) {
                assert!((y(&run) - 104.5).abs() < 0.001);
                assert_eq!(run.actor.vertical.speed, 0.0);
            }
            if (release..first_move).contains(&frame) {
                assert!((y(&run) - 107.0).abs() < 0.001);
            }
            if frame == first_move {
                assert!((y(&run) - 103.0).abs() < 0.001);
                assert_eq!(run.actor.vertical.speed, -240.0);
            }
        }
        let before = y(&run);
        run.step_with_buffered_dash_lifecycle(
            &m,
            input,
            grip,
            DashInput {
                pressed: true,
                held: true,
            },
        )
        .unwrap();
        assert_eq!(y(&run), before, "the second dash should begin in hitstop");
        assert_eq!(run.actor.vertical.speed, 0.0);
    }
}

#[test]
fn ridge_gate_blocks_departure_but_closes_after_overlap_on_entry() {
    use strawberry_parity::room_run::{DashInput, GripInput};

    let mut m = map();
    let room = &mut m.root.children[0].children[0];
    room.attributes[1].1 = Value::Byte(0);
    room.attributes[2].1 = Value::Byte(0);
    room.attributes[3].1 = Value::Byte(192);
    room.attributes[4].1 = Value::Byte(192);
    room.children[0].attributes[0].1 =
        Value::Text(format!("{}{}", "\n".repeat(12), "1".repeat(24)).into());
    let gate = |x, node: Option<u8>| Node {
        name: "ridgeGate",
        attributes: vec![
            ("x", Value::Byte(x)),
            ("y", Value::Byte(64)),
            ("width", Value::Byte(16)),
            ("height", Value::Byte(32)),
        ],
        children: node
            .into_iter()
            .map(|x| Node {
                name: "node",
                attributes: vec![("x", Value::Byte(x)), ("y", Value::Byte(64))],
                children: vec![],
            })
            .collect(),
    };
    room.children.push(Node {
        name: "entities",
        attributes: vec![],
        children: vec![gate(64, Some(96)), gate(144, None)],
    });
    let mut from_outside = RoomRun::load(&m, "lvl_test", checkpoint(50, 96)).unwrap();
    from_outside.enable_ordinary_dash();
    for _ in 0..28 {
        from_outside
            .step_with_buffered_dash_lifecycle(
                &m,
                RoomInput::from_code(b'2').unwrap(),
                GripInput::default(),
                DashInput::default(),
            )
            .unwrap();
    }
    assert_eq!(from_outside.actor.horizontal.position(), 60);
    assert_eq!(
        from_outside.ridge_gate_rectangles().collect::<Vec<_>>(),
        [[64, 64, 80, 96], [144, 64, 160, 96]]
    );
    let mut inside = RoomRun::load(&m, "lvl_test", checkpoint(76, 96)).unwrap();
    inside.enable_ordinary_dash();
    assert_eq!(
        inside.ridge_gate_rectangles().collect::<Vec<_>>(),
        [[144, 64, 160, 96]]
    );
    let mut last = 96;
    for age in 1..=92 {
        inside
            .step_with_buffered_dash_lifecycle(
                &m,
                RoomInput::from_code(if age < 22 { b'3' } else { b'0' }).unwrap(),
                GripInput::default(),
                DashInput::default(),
            )
            .unwrap();
        let x = inside.ridge_gate_rectangles().next().unwrap()[0];
        assert!((64..=last).contains(&x));
        if age <= 32 {
            assert_eq!(x, 96);
        }
        last = x;
    }
    assert_eq!(last, 64);
}

#[test]
fn ridge_gates_wait_for_their_collectables() {
    let mut m = map();
    let room = &mut m.root.children[0].children[0];
    let gate = |x, requirement| Node {
        name: "ridgeGate",
        attributes: vec![
            ("x", Value::Byte(x)),
            ("y", Value::Byte(8)),
            ("width", Value::Byte(8)),
            ("height", Value::Byte(8)),
            requirement,
        ],
        children: vec![],
    };
    room.children.push(Node {
        name: "entities",
        attributes: vec![],
        children: vec![
            gate(0, ("strawberries", Value::Text("sample:1".into()))),
            gate(8, ("keys", Value::Text("sample:2".into()))),
            gate(16, ("keys", Value::Text("".into()))),
        ],
    });
    let r = RoomRun::load(&m, "lvl_test", checkpoint(-14, 24)).unwrap();
    assert_eq!(
        r.ridge_gate_rectangles().collect::<Vec<_>>(),
        [[-16, 16, -8, 24]]
    );
}

#[test]
fn ridge_arrow_block_holds_a_rider_then_moves_to_the_ceiling_and_breaks() {
    use strawberry_parity::room_run::GripInput;

    let mut m = map();
    let room = &mut m.root.children[0].children[0];
    room.attributes.retain(|(k, _)| *k != "height");
    room.attributes.push(("height", Value::Int(128)));
    room.children = vec![
        Node {
            name: "solids",
            attributes: vec![("innerText", Value::Text("1111".into()))],
            children: vec![],
        },
        Node {
            name: "entities",
            attributes: vec![],
            children: vec![
                Node {
                    name: "moveBlock",
                    attributes: vec![
                        ("x", Value::Int(8)),
                        ("y", Value::Int(64)),
                        ("width", Value::Int(16)),
                        ("height", Value::Int(8)),
                        ("direction", Value::Text("Up".into())),
                    ],
                    children: vec![],
                },
                Node {
                    name: "player",
                    attributes: vec![("x", Value::Int(16)), ("y", Value::Int(64))],
                    children: vec![],
                },
                Node {
                    name: "spikesLeft",
                    attributes: vec![
                        ("x", Value::Int(8)),
                        ("y", Value::Int(64)),
                        ("height", Value::Int(8)),
                    ],
                    children: vec![],
                },
                Node {
                    name: "spikesDown",
                    attributes: vec![
                        ("x", Value::Int(0)),
                        ("y", Value::Int(100)),
                        ("width", Value::Int(8)),
                    ],
                    children: vec![],
                },
            ],
        },
    ];
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-16, 72)).unwrap();
    run.enable_spike_respawn(&m).unwrap();
    let static_spike = [-32, 108, -24, 111];
    let moving_spike = [-27, 72, -24, 80];
    assert_eq!(
        run.spike_rectangles().collect::<Vec<_>>(),
        [moving_spike, static_spike]
    );
    let idle = RoomInput::from_code(b'0').unwrap();
    let grip = GripInput::default();
    let original = Some([-24, 72, -8, 80]);
    assert_eq!(run.ridge_mover_rectangles().next(), original);
    for _ in 0..12 {
        run.step_with_lifecycle(&m, idle, grip).unwrap();
        assert_eq!(run.ridge_mover_rectangles().next(), original);
    }
    for _ in 0..8 {
        run.step_with_lifecycle(&m, idle, grip).unwrap();
    }
    let lifted = run.ridge_mover_rectangles().next().unwrap();
    assert!(lifted[1] < 72);
    assert_eq!(i64::from(run.actor.vertical.axis.position()), lifted[1]);

    let shifted = [-27, lifted[1], -24, lifted[1] + 8];
    assert_eq!(
        run.spike_rectangles().collect::<Vec<_>>(),
        [shifted, static_spike]
    );
    // Reinitializing the spike field while a block is moving keeps its anchor.
    run.enable_spike_respawn(&m).unwrap();
    assert_eq!(
        run.spike_rectangles().collect::<Vec<_>>(),
        [shifted, static_spike]
    );

    // Remove the rider from the path; the armed block continues independently.
    let mut last_top = lifted[1];
    let mut broke = false;
    for _ in 0..140 {
        run.actor = checkpoint(-31, 74);
        run.step_with_lifecycle(&m, idle, grip).unwrap();
        match run.ridge_mover_rectangles().next() {
            Some(rect) => last_top = rect[1],
            None => {
                broke = true;
                break;
            }
        }
    }
    assert!(broke);
    assert_eq!(run.spike_rectangles().collect::<Vec<_>>(), [static_spike]);
    assert_eq!(last_top, 16, "must stop at the room-local ceiling");
    for _ in 0..150 {
        run.actor = checkpoint(-31, 74);
        run.step_with_lifecycle(&m, idle, grip).unwrap();
    }
    assert_eq!(run.ridge_mover_rectangles().next(), original);
    assert_eq!(
        run.spike_rectangles().collect::<Vec<_>>(),
        [moving_spike, static_spike]
    );
}

#[test]
fn neutral_climb_jump_samples_away_input_once_before_the_window_expires() {
    use strawberry_parity::{movement::Direction, room_run::GripInput};

    for (side, column, away, toward) in [
        (1, 12, Direction::Left, Direction::Right),
        (-1, 11, Direction::Right, Direction::Left),
    ] {
        let mut m = dash_refill_room();
        let tile = format!("{}1\n", "0".repeat(column));
        m.root.children[0].children[0].children.push(Node {
            name: "solids",
            attributes: vec![("innerText", Value::Text(tile.repeat(20).into()))],
            children: vec![],
        });
        for (neutral_frames, refund, release) in [
            (2, true, false),
            (2, true, true),
            (10, true, false),
            (11, false, false),
        ] {
            let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-4 * side, 105)).unwrap();
            run.enable_ordinary_dash();
            let grab = GripInput {
                held: true,
                ..GripInput::default()
            };
            let idle = GripInput::default();
            let jump = |direction| RoomInput {
                direction,
                jump_held: true,
            };
            run.step_with_dash(
                RoomInput {
                    direction: toward,
                    jump_held: false,
                },
                grab,
                false,
            )
            .unwrap();
            assert!(run.attached());
            let stamina = run.stamina();
            let rise = run
                .step_with_dash(jump(Direction::Neutral), grab, false)
                .unwrap();
            assert!(rise.motion.jumped && !run.attached());
            assert_eq!(run.actor.horizontal.position(), -4 * side);
            assert_eq!(run.actor.horizontal_speed, 0.0);
            assert_eq!(run.actor.vertical.speed, -105.0);
            assert_eq!(run.stamina(), stamina - 27.5);
            for _ in 0..neutral_frames {
                let row = run
                    .step_with_dash(jump(Direction::Neutral), idle, false)
                    .unwrap();
                assert!(!row.motion.jumped);
                assert_eq!(run.actor.horizontal_speed, 0.0);
            }

            run.step_with_dash(jump(away), idle, false).unwrap();
            let away_speed = -run.actor.horizontal_speed * side as f32;
            assert!((10.0..12.0).contains(&away_speed));
            assert_eq!(run.stamina(), stamina - 27.5);
            let row = run
                .step_with_dash(
                    jump(if release { Direction::Neutral } else { away }),
                    idle,
                    false,
                )
                .unwrap();
            let away_speed = -run.actor.horizontal_speed * side as f32;
            let expected_stamina = if refund { stamina } else { stamina - 27.5 };
            assert!(!row.motion.jumped);
            assert_eq!(run.stamina(), expected_stamina);
            assert!(if refund {
                (115.0..130.0).contains(&away_speed)
            } else {
                (20.0..23.0).contains(&away_speed)
            });
            if neutral_frames == 2 {
                assert_eq!(run.actor.vertical.speed, -105.0);
            }
            run.step_with_dash(jump(away), idle, false).unwrap();
            assert_eq!(run.stamina(), expected_stamina);
        }
    }
}

#[test]
fn golden_ridge_c09_uses_its_touch_switch_without_enabling_other_maps() {
    use strawberry_parity::room_run::{DashButtons, GripInput, LifecycleEvent};

    let mut m = map();
    m.name = "4-GoldenRidge";
    let room = &mut m.root.children[0].children[0];
    room.attributes.retain(|(key, _)| *key != "name");
    room.attributes
        .push(("name", Value::Text("lvl_c-09".into())));
    let at = |name, x, y| Node {
        name,
        attributes: vec![("x", Value::Int(x)), ("y", Value::Int(y))],
        children: vec![],
    };
    let mut gate = at("switchGate", 16, 0);
    gate.attributes
        .extend([("width", Value::Int(8)), ("height", Value::Int(8))]);
    gate.children.push(at("node", 22, 0));
    room.children.push(Node {
        name: "entities",
        attributes: vec![],
        children: vec![at("touchSwitch", 8, 10), gate],
    });

    let mut run = RoomRun::load(&m, "lvl_c-09", checkpoint(-24, 24)).unwrap();
    run.enable_ordinary_dash();
    assert_eq!(
        run.old_site_switch_markers().collect::<Vec<_>>(),
        vec![([-16, 8, -8, 16], None), ([-32, 10, -16, 26], Some(false))]
    );
    for _ in 0..180 {
        let (_, lifecycle) = run
            .step_with_dash_buttons_lifecycle(
                &m,
                RoomInput::from_code(b'0').unwrap(),
                GripInput::default(),
                DashButtons::default(),
            )
            .unwrap();
        assert_eq!(lifecycle, LifecycleEvent::Active);
    }
    assert_eq!(
        run.old_site_switch_markers().collect::<Vec<_>>(),
        vec![([-10, 8, -2, 16], None), ([-32, 10, -16, 26], Some(true))]
    );

    m.name = "other";
    let other = RoomRun::load(&m, "lvl_c-09", checkpoint(-24, 24)).unwrap();
    assert_eq!(other.old_site_switch_markers().count(), 0);
}

fn golden_ridge_test_gondola(with_rail: bool) -> Map<'static> {
    let mut m = dash_refill_room();
    m.name = "4-GoldenRidge";
    let level = &mut m.root.children[0].children[0];
    level.attributes[0].1 = Value::Text("lvl_d-10".into());
    level.children[0].children = vec![Node {
        name: "gondola",
        attributes: vec![
            ("x", Value::Short(160)),
            ("y", Value::Byte(112)),
            ("active", Value::Bool(true)),
        ],
        children: vec![],
    }];
    let mut rows = vec![String::new(); 15];
    rows[14] = "1".repeat(16);
    if with_rail {
        // A shore flush with the dock, supporting the body after it leaves the car.
        rows[9] = format!("{}{}", "0".repeat(124), "1".repeat(20));
    }
    level.children.push(Node {
        name: "solids",
        attributes: vec![(
            "innerText",
            Value::Text(
                rows.join(
                    "
",
                )
                .into(),
            ),
        )],
        children: vec![],
    });

    if with_rail {
        level.attributes[3].1 = Value::Short(1280);
        level.children[0].children[0].children.push(Node {
            name: "node",
            attributes: vec![("x", Value::Short(960)), ("y", Value::Byte(72))],
            children: vec![],
        });
    }
    m
}

#[test]
fn golden_ridge_gondola_approach_keeps_normal_controls_until_the_strict_edge() {
    use strawberry_parity::room_run::{GondolaPhase, GripInput, LifecycleEvent};

    let m = golden_ridge_test_gondola(false);
    let neutral = RoomInput::from_code(b'0').unwrap();
    let grip = GripInput::default();
    let mut at_edge = RoomRun::load(&m, "lvl_d-10", checkpoint(16, 120)).unwrap();
    at_edge.enable_ordinary_dash();
    for _ in 0..10 {
        at_edge
            .step_with_dash_lifecycle(&m, neutral, grip, false)
            .unwrap();
        assert_eq!(at_edge.gondola_phase(), GondolaPhase::Exploring);
    }

    for (x, y) in [(17, 120), (40, 100), (95, 120)] {
        let mut run = RoomRun::load(&m, "lvl_d-10", checkpoint(x, y)).unwrap();
        run.enable_ordinary_dash();
        assert_eq!(run.gondola_floor_marker(), Some([32, 120, 96, 128]));
        run.step_with_dash_lifecycle(&m, neutral, grip, false)
            .unwrap();
        assert_eq!(run.gondola_phase(), GondolaPhase::Exploring);
        run.step_with_dash_lifecycle(&m, neutral, grip, false)
            .unwrap();
        assert_eq!(run.gondola_phase(), GondolaPhase::Approach);
        // Ordinary controls stay ignored through the authored approach.
        let left_jump = RoomInput::from_code(b'5').unwrap();
        for _ in 0..100 {
            let (_, event) = run
                .step_with_dash_lifecycle(&m, left_jump, grip, true)
                .unwrap();
            assert_eq!(event, LifecycleEvent::Active);
        }
        assert_eq!(run.gondola_phase(), GondolaPhase::Waiting);
        assert!(!run.gondola_cue(), "a parked car needs a rail node to ride");
        assert!(run.actor.horizontal.position().abs_diff(80) <= 1);
        assert_eq!(run.actor.vertical.axis.position(), 120);
        assert_eq!(run.actor.horizontal_speed, 0.0);
    }
}

#[test]
fn golden_ridge_gondola_requires_both_walks_after_docking() {
    use strawberry_parity::room_run::{GondolaPhase, GripInput, LifecycleEvent};

    let m = golden_ridge_test_gondola(true);
    let mut run = RoomRun::load(&m, "lvl_d-10", checkpoint(17, 120)).unwrap();
    run.enable_ordinary_dash();
    let tick = |run: &mut RoomRun| {
        let (_, ev) = run
            .step_with_dash_lifecycle(
                &m,
                RoomInput::from_code(b'5').unwrap(),
                GripInput::default(),
                true,
            )
            .unwrap();
        assert_eq!(ev, LifecycleEvent::Active);
    };

    assert!(!run.gondola_cue());
    for _ in 0..2 {
        run.step_with_dash_lifecycle(
            &m,
            RoomInput::from_code(b'0').unwrap(),
            GripInput::default(),
            false,
        )
        .unwrap();
    }
    for _ in 0..100 {
        tick(&mut run);
    }
    assert_eq!(run.gondola_phase(), GondolaPhase::Waiting);
    assert_eq!(run.gondola_floor_marker(), Some([32, 120, 96, 128]));

    assert!(run.gondola_cue());
    assert_eq!(run.gondola_phase(), GondolaPhase::SteppingAside);
    assert!(!run.gondola_cue());
    for _ in 0..60 {
        tick(&mut run);
    }
    assert_eq!(run.gondola_phase(), GondolaPhase::Aside);
    assert!(run.gondola_cue());
    assert_eq!(run.gondola_phase(), GondolaPhase::Boarding);
    assert!(!run.gondola_cue());
    for _ in 0..40 {
        tick(&mut run);
    }
    assert_eq!(run.gondola_phase(), GondolaPhase::Departure);

    let old_rider = run.actor;
    assert!(run.gondola_cue());
    assert_eq!(run.gondola_phase(), GondolaPhase::Riding);
    for _ in 0..10 {
        tick(&mut run);
    }
    assert!(!run.gondola_cue());
    let first = run.gondola_floor_marker().unwrap();
    assert!(first[0] > 32 && first[1] < 120);
    assert_eq!(
        (run.actor.horizontal_speed, run.actor.vertical.speed),
        (0.0, 0.0)
    );
    // Run through the rail's midpoint and the settled passenger pose.
    for _ in 0..450 {
        tick(&mut run);
    }
    assert_eq!(run.gondola_phase(), GondolaPhase::Center);
    assert_eq!(run.gondola_floor_marker(), Some([432, 100, 496, 108]));
    assert_eq!(
        run.actor.horizontal.position(),
        old_rider.horizontal.position() + 400
    );
    assert_eq!(
        run.actor.horizontal.remainder(),
        old_rider.horizontal.remainder()
    );
    assert_eq!(run.actor.vertical.axis.position(), 100);
    let parked = run.actor;
    for _ in 0..25 {
        tick(&mut run);
    }
    assert_eq!(run.gondola_phase(), GondolaPhase::Center);
    assert_eq!(run.actor.horizontal, parked.horizontal);
    assert_eq!(run.actor.vertical.axis, parked.vertical.axis);

    assert!(run.gondola_breath_view().is_none());
    assert!(run.gondola_cue());
    assert_eq!(run.gondola_phase(), GondolaPhase::Breathing);
    assert!(!run.gondola_cue(), "no shortcut through the trial");
    let initial = run.gondola_breath_view().unwrap();
    tick(&mut run);
    let first = run.gondola_breath_view().unwrap();
    assert!(first.feather < initial.feather);
    let mut previous = initial;
    for _ in 0..6_000 {
        let view = run.gondola_breath_view().unwrap();
        let held = view.feather + (view.feather - previous.feather) * 13.0 > view.target_center;
        let (_, ev) = run
            .step_with_dash_lifecycle(
                &m,
                RoomInput::from_code(if held { b'5' } else { b'0' }).unwrap(),
                GripInput::default(),
                true,
            )
            .unwrap();
        assert_eq!(ev, LifecycleEvent::Active);
        previous = view;
        if run.gondola_phase() == GondolaPhase::BreathComplete {
            break;
        }
    }
    assert_eq!(run.gondola_phase(), GondolaPhase::BreathComplete);
    assert_eq!(run.gondola_breath_view().unwrap().progress, 1.0);
    assert_eq!(run.gondola_floor_marker(), Some([432, 100, 496, 108]));
    assert_eq!(run.actor.horizontal, parked.horizontal);
    assert_eq!(run.actor.vertical.axis, parked.vertical.axis);

    assert!(run.gondola_cue());
    assert_eq!(run.gondola_phase(), GondolaPhase::RidingFar);
    assert!(run.gondola_breath_view().is_none());
    assert!(!run.gondola_cue());
    let mut last_x = 432;
    for _ in 0..500 {
        tick(&mut run);
        let x = run.gondola_floor_marker().unwrap()[0];
        assert!((last_x..=832).contains(&x));
        last_x = x;
        if run.gondola_phase() == GondolaPhase::Docking {
            break;
        }
    }
    assert_eq!(run.gondola_phase(), GondolaPhase::Docking);
    assert_eq!(run.gondola_floor_marker(), Some([832, 80, 896, 88]));
    assert_eq!(
        run.actor.horizontal.position(),
        parked.horizontal.position() + 397
    );
    assert_eq!(
        run.actor.horizontal.remainder(),
        parked.horizontal.remainder()
    );
    assert_eq!(run.actor.vertical.axis.position(), 80);
    assert_eq!(
        (run.actor.horizontal_speed, run.actor.vertical.speed),
        (0.0, 0.0)
    );
    let docked_rider = run.actor;
    tick(&mut run);
    assert_ne!(run.actor.horizontal, docked_rider.horizontal);
    assert!(!run.gondola_cue());
    for _ in 1..33 {
        tick(&mut run);
    }
    assert_eq!(run.gondola_phase(), GondolaPhase::Docking);
    tick(&mut run);
    assert_eq!(run.gondola_phase(), GondolaPhase::FarDock);
    assert_eq!(run.actor.horizontal, docked_rider.horizontal);
    assert_eq!(run.actor.vertical.axis, docked_rider.vertical.axis);
    for _ in 0..30 {
        tick(&mut run);
    }
    assert_eq!(run.gondola_phase(), GondolaPhase::FarDock);
    assert_eq!(run.actor.horizontal, docked_rider.horizontal);
    assert!(run.gondola_cue());
    assert_eq!(run.gondola_phase(), GondolaPhase::Disembarking);
    assert!(!run.gondola_cue(), "cannot skip the walk");

    tick(&mut run);
    assert_eq!(run.actor.horizontal, docked_rider.horizontal);
    assert!(run.actor.horizontal_speed > 0.0);
    for _ in 0..120 {
        tick(&mut run);
    }
    assert_eq!(run.gondola_phase(), GondolaPhase::OnShore);
    let shore = run.actor.horizontal.position();
    assert!((939..=943).contains(&shore), "{shore}");
    assert_eq!(run.actor.vertical.axis, docked_rider.vertical.axis);
    assert_eq!(run.actor.horizontal_speed, 0.0);
    let floor = run.gondola_floor_marker();
    for _ in 0..30 {
        tick(&mut run);
    }
    assert_eq!(run.gondola_phase(), GondolaPhase::OnShore);

    assert!(run.gondola_cue());
    assert_eq!(run.gondola_phase(), GondolaPhase::SteppingBack);
    assert!(!run.gondola_cue(), "cannot skip the farewell step");
    for _ in 0..24 {
        tick(&mut run);
    }
    assert_eq!(run.gondola_phase(), GondolaPhase::Finished);
    let end = run.actor.horizontal.position();
    assert!((933..shore).contains(&end), "{end}");
    assert_eq!(run.actor.horizontal_speed, 0.0);
    assert_eq!(run.actor.vertical.axis, docked_rider.vertical.axis);
    assert_eq!(run.gondola_floor_marker(), floor);
    assert!(!run.gondola_cue());
}

#[test]
fn mirror_entrance_locks_normal_controls_until_the_ordered_dialogue_closes() {
    use strawberry_parity::{
        movement::Direction,
        room_run::{DashButtons, DashInput, GripInput, LifecycleEvent},
    };

    let mut m = map();
    m.name = "5-MirrorTemple";
    let level = &mut m.root.children[0].children[0];
    level.attributes[0].1 = Value::Text("lvl_a-00b".into());
    let start = checkpoint(-16, 24);
    let mut run = RoomRun::load(&m, "lvl_a-00b", start).unwrap();
    run.enable_ordinary_dash();
    run.enable_buffered_jump();
    assert!(run.mirror_entrance_facing().is_none());
    assert!(run.enable_mirror_entrance(&m));
    assert_eq!(run.mirror_entrance_facing(), Some(Direction::Left));
    assert!(!run.mirror_entrance_finish());
    assert!(!run.mirror_entrance_cue(1));
    let right = RoomInput {
        direction: Direction::Right,
        jump_held: true,
    };
    for _ in 0..64 {
        let (tick, life) = run
            .step_with_dash_buttons_lifecycle(
                &m,
                right,
                GripInput::default(),
                DashButtons {
                    ordinary: DashInput {
                        pressed: true,
                        held: true,
                    },
                    ..DashButtons::default()
                },
            )
            .unwrap();
        assert_eq!(life, LifecycleEvent::Active);
        assert!(tick.side_exit.is_none() && !tick.left_bounds && !tick.motion.jumped);
        assert_eq!(run.actor.horizontal, start.horizontal);
        assert_eq!(run.actor.vertical.axis, start.vertical.axis);
        assert_eq!(
            (run.actor.horizontal_speed, run.actor.vertical.speed),
            (0.0, 0.0)
        );
    }
    assert!(run.mirror_entrance_cue(0));
    assert_eq!(run.mirror_entrance_facing(), Some(Direction::Right));
    assert!(run.mirror_entrance_cue(1));
    assert!(!run.mirror_entrance_cue(2));
    assert!(run.mirror_entrance_cue(1));
    assert!(run.mirror_entrance_cue(2));
    assert!(!run.mirror_entrance_cue(2));
    assert_eq!(run.mirror_entrance_facing(), Some(Direction::Right));
    assert!(run.mirror_entrance_finish());
    assert!(run.mirror_entrance_facing().is_none());
    assert!(!run.mirror_entrance_finish());
    let no_jump = RoomInput {
        jump_held: false,
        ..right
    };
    for _ in 0..3 {
        run.step_with_dash_buttons_lifecycle(
            &m,
            no_jump,
            GripInput::default(),
            DashButtons::default(),
        )
        .unwrap();
    }
    assert!(run.actor.horizontal.position() > start.horizontal.position());
}

#[test]
fn mirror_swap_blocks_launch_together_and_carry_the_rider_there_and_back() {
    use strawberry_parity::{
        climb::ClimbMotion,
        movement::Direction,
        room_run::{DashButtons, DashInput, GripInput, LifecycleEvent},
    };
    let mut m = map();
    m.name = "5-MirrorTemple";
    let level = &mut m.root.children[0].children[0];
    level.attributes[3].1 = Value::Short(128);
    level.attributes[4].1 = Value::Short(128);
    let block = |x, y, to_x, to_y| Node {
        name: "swapBlock",
        attributes: vec![
            ("x", Value::Byte(x)),
            ("y", Value::Byte(y)),
            ("width", Value::Byte(24)),
            ("height", Value::Byte(16)),
        ],
        children: vec![Node {
            name: "node",
            attributes: vec![("x", Value::Byte(to_x)), ("y", Value::Byte(to_y))],
            children: Vec::new(),
        }],
    };
    level.children = vec![Node {
        name: "entities",
        attributes: Vec::new(),
        children: vec![block(32, 64, 32, 40), block(72, 64, 96, 64)],
    }];

    let start = checkpoint(12, 72);
    let mut run = RoomRun::load(&m, "lvl_test", start).unwrap();
    run.enable_ordinary_dash();
    let tick = |run: &mut RoomRun, down: bool, pressed: bool| {
        let (_, life) = run
            .step_with_dash_buttons_lifecycle(
                &m,
                RoomInput {
                    direction: Direction::Neutral,
                    jump_held: false,
                },
                GripInput {
                    held: false,
                    motion: if down {
                        ClimbMotion::Down
                    } else {
                        ClimbMotion::Hold
                    },
                },
                DashButtons {
                    ordinary: DashInput {
                        pressed,
                        held: pressed,
                    },
                    ..DashButtons::default()
                },
            )
            .unwrap();
        assert_eq!(life, LifecycleEvent::Active);
    };

    let waiting = [([0, 72, 24, 88], false), ([40, 72, 64, 88], false)];
    for _ in 0..12 {
        tick(&mut run, false, false);
        assert!(run.swap_block_rectangles().eq(waiting));
    }
    tick(&mut run, true, true);
    for _ in 0..3 {
        tick(&mut run, true, false);
        assert!(run.swap_block_rectangles().eq(waiting));
    }
    tick(&mut run, true, false);
    assert_eq!(run.actor.vertical.axis.position(), 70);
    assert!(run.swap_block_rectangles().all(|(_, hold)| hold));
    for _ in 0..20 {
        tick(&mut run, false, false);
    }
    assert!(run
        .swap_block_rectangles()
        .eq([([0, 48, 24, 64], true), ([64, 72, 88, 88], true)]));
    assert_eq!(run.actor.vertical.axis.position(), 48);
    for _ in 0..145 {
        tick(&mut run, false, false);
    }
    assert!(run.swap_block_rectangles().eq(waiting));
    assert_eq!(run.actor.horizontal.position(), 12);
    assert_eq!(run.actor.vertical.axis.position(), 72);
}

fn mirror_phone_fixture() -> Map<'static> {
    let mut m = map();
    m.name = "5-MirrorTemple";
    let level = &mut m.root.children[0].children[0];
    level.attributes[0].1 = Value::Text("lvl_a-00c".into());
    level.children.push(Node {
        name: "triggers",
        attributes: vec![],
        children: vec![Node {
            name: "interactTrigger",
            attributes: vec![
                ("event", Value::Text("ch5_theo_phone".into())),
                ("x", Value::Int(4)),
                ("y", Value::Int(4)),
                ("width", Value::Int(24)),
                ("height", Value::Int(12)),
            ],
            children: vec![],
        }],
    });
    m
}

#[test]
fn mirror_phone_locks_moves_then_releases_without_changing_collider() {
    use strawberry_parity::{
        movement::Direction,
        room_run::{DashButtons, DashInput, GripInput, LifecycleEvent},
    };
    let m = mirror_phone_fixture();
    for (x, facing) in [(-7, Direction::Left), (-25, Direction::Right)] {
        let mut run = RoomRun::load(&m, "lvl_a-00c", checkpoint(x, 24)).unwrap();
        assert!(!run.begin_mirror_phone());
        run.enable_ordinary_dash();
        assert!(run.begin_mirror_phone());
        assert_eq!(run.mirror_phone_facing(), Some(facing));
        assert!(!run.mirror_phone_cue(1));
        assert!(!run.mirror_phone_finish());
        let tick = |run: &mut RoomRun, dash, controls_locked| {
            let (row, life) = run
                .step_with_dash_buttons_lifecycle(
                    &m,
                    RoomInput::from_code(b'3').unwrap(),
                    GripInput::default(),
                    DashButtons {
                        ordinary: DashInput {
                            pressed: dash,
                            held: dash,
                        },
                        ..DashButtons::default()
                    },
                )
                .unwrap();
            assert_eq!(life, LifecycleEvent::Active);
            assert!(!row.motion.jumped && row.side_exit.is_none());
            if controls_locked {
                assert!(row.motion.before_move_grounded);
            }
        };
        for _ in 0..15 {
            tick(&mut run, true, true);
            assert_eq!(run.actor.horizontal.position(), x);
            assert_eq!(run.actor.horizontal_speed, 0.0);
        }
        assert!(run.mirror_phone_cue(0));
        tick(&mut run, true, true);
        assert_eq!(run.actor.horizontal.position(), x); // old speed moves first
        assert!(run.actor.horizontal_speed != 0.0);
        for _ in 0..60 {
            tick(&mut run, true, true);
        }
        assert!(run.mirror_phone_ducking());
        assert!(!run.mirror_phone_picking_up());
        assert!((run.actor.horizontal.position() + 16).abs() <= 1);
        assert_eq!(run.actor.vertical.axis.position(), 24);
        assert_eq!(run.collider_height(), 11);
        assert!(run.mirror_phone_cue(1));
        assert!(!run.mirror_phone_ducking());
        assert!(run.mirror_phone_finish());
        assert_eq!(run.mirror_phone_facing(), None);
        assert!(!run.begin_mirror_phone());
        let x = run.actor.horizontal.position();
        for _ in 0..5 {
            tick(&mut run, false, false);
        }
        assert!(run.actor.horizontal.position() > x);
    }
}

#[test]
fn mirror_phone_rejects_air_outside_trigger_unrelated_map_and_duplicate_geometry() {
    let mut m = mirror_phone_fixture();
    for (x, y) in [(-1, 24), (-16, 20)] {
        let mut run = RoomRun::load(&m, "lvl_a-00c", checkpoint(x, y)).unwrap();
        run.enable_ordinary_dash();
        assert!(!run.begin_mirror_phone());
    }
    m.name = "not-temple";
    let mut run = RoomRun::load(&m, "lvl_a-00c", checkpoint(-7, 24)).unwrap();
    run.enable_ordinary_dash();
    assert!(!run.begin_mirror_phone());
    m.name = "5-MirrorTemple";
    let children = &mut m.root.children[0].children[0].children[1].children;
    let duplicate = Node {
        name: children[0].name,
        attributes: vec![("event", Value::Text("ch5_theo_phone".into()))],
        children: vec![],
    };
    children.push(duplicate);
    assert!(RoomRun::load(&m, "lvl_a-00c", checkpoint(-7, 24)).is_err());
}

fn mirror_booster_and_gate_map() -> Map<'static> {
    let mut m = map();
    m.name = "5-MirrorTemple";
    let level = |name, x, entities| Node {
        name: "level",
        attributes: vec![
            ("name", Value::Text(name)),
            ("x", Value::Int(x)),
            ("y", Value::Int(0)),
            ("width", Value::Int(240)),
            ("height", Value::Int(88)),
        ],
        children: vec![
            Node {
                name: "solids",
                attributes: vec![(
                    "innerText",
                    Value::Text(
                        format!("{}{}", ("0".repeat(30) + "\n").repeat(8), "1".repeat(30)).into(),
                    ),
                )],
                children: vec![],
            },
            Node {
                name: "entities",
                attributes: vec![],
                children: entities,
            },
        ],
    };
    m.root.children[0].children = vec![
        level(
            "lvl_a-00".into(),
            0,
            vec![
                Node {
                    name: "booster",
                    attributes: vec![
                        ("red", Value::Bool(true)),
                        ("x", Value::Byte(32)),
                        ("y", Value::Byte(32)),
                    ],
                    children: vec![],
                },
                Node {
                    name: "dashSwitchH",
                    attributes: vec![
                        ("x", Value::Byte(112)),
                        ("y", Value::Byte(24)),
                        ("leftSide", Value::Bool(false)),
                        ("persistent", Value::Bool(true)),
                    ],
                    children: vec![],
                },
                Node {
                    name: "templeGate",
                    attributes: vec![
                        ("x", Value::Byte(148)),
                        ("y", Value::Byte(24)),
                        ("height", Value::Byte(40)),
                        ("type", Value::Text("NearestSwitch".into())),
                    ],
                    children: vec![],
                },
            ],
        ),
        level("lvl_a-01".into(), 240, vec![]),
    ];
    m
}

#[test]
fn mirror_red_booster_switch_holds_then_opens_and_persists() {
    use strawberry_parity::{
        movement::Direction,
        room_run::{DashButtons, GripInput, SideExit},
    };
    let m = mirror_booster_and_gate_map();
    let mut run = RoomRun::load(&m, "lvl_a-00", checkpoint(32, 38)).unwrap();
    run.enable_ordinary_dash();
    let tick = |run: &mut RoomRun, direction| {
        run.step_with_dash_buttons_lifecycle(
            &m,
            RoomInput {
                direction,
                jump_held: false,
            },
            GripInput::default(),
            DashButtons::default(),
        )
        .unwrap()
        .0
    };
    assert_eq!(run.temple_passage_markers().count(), 2);
    assert!(run.red_booster_marker().is_some());
    tick(&mut run, Direction::Neutral);
    assert!(run.red_booster_marker().is_none());
    for _ in 0..21 {
        tick(&mut run, Direction::Neutral);
    }
    assert_eq!(run.actor.horizontal.position(), 32);
    tick(&mut run, Direction::Neutral);
    assert_eq!(run.actor.horizontal_speed, 240.0);
    for _ in 0..60 {
        tick(&mut run, Direction::Neutral);
        if run.temple_passage_markers().count() == 1 {
            break;
        }
    }
    assert_eq!(run.actor.horizontal.position(), 108);
    assert_eq!(run.actor.horizontal_speed, 240.0);
    for _ in 0..22 {
        assert_eq!(run.temple_passage_markers().count(), 1);
        tick(&mut run, Direction::Neutral);
    }
    assert_eq!(run.temple_passage_markers().count(), 1);
    tick(&mut run, Direction::Neutral);
    assert_eq!(run.temple_passage_markers().count(), 0);
    let next = (0..100).find_map(|_| {
        let row = tick(&mut run, Direction::Right);
        row.side_exit
    });
    assert_eq!(next, Some(SideExit::Right));
    let mut east = run.enter_side_room(&m, SideExit::Right).unwrap();
    let back = (0..30).find_map(|_| tick(&mut east, Direction::Left).side_exit);
    assert_eq!(back, Some(SideExit::Left));
    let west = east.enter_side_room(&m, SideExit::Left).unwrap();
    assert_eq!(west.temple_passage_markers().count(), 0);
}

#[test]
fn mirror_temple_gate_blocks_walking_without_dash_switch() {
    use strawberry_parity::{
        movement::Direction,
        room_run::{DashButtons, GripInput},
    };
    let m = mirror_booster_and_gate_map();
    let mut run = RoomRun::load(&m, "lvl_a-00", checkpoint(132, 64)).unwrap();
    run.enable_ordinary_dash();
    for _ in 0..90 {
        let (row, _) = run
            .step_with_dash_buttons_lifecycle(
                &m,
                RoomInput {
                    direction: Direction::Right,
                    jump_held: false,
                },
                GripInput::default(),
                DashButtons::default(),
            )
            .unwrap();
        assert_eq!(row.side_exit, None);
    }
    assert_eq!(run.actor.horizontal.position(), 144);
    assert_eq!(run.temple_passage_markers().count(), 2);
}

#[test]
fn mirror_scoped_rooms_register_and_capture_red_boosters() {
    use strawberry_parity::{
        movement::Direction,
        room_run::{DashButtons, GripInput, LifecycleEvent},
    };
    for name in ["lvl_a-03", "lvl_a-05", "lvl_a-08"] {
        let mut m = mirror_booster_and_gate_map();
        let room = &mut m.root.children[0].children[0];
        room.attributes[0].1 = Value::Text(name.into());
        // This fixture covers boosters without another room's gate pair.
        room.children[1]
            .children
            .retain(|node| node.name == "booster");
        let mut room = RoomRun::load(&m, name, checkpoint(32, 38)).unwrap();
        room.enable_ordinary_dash();
        assert_eq!(room.red_booster_markers().count(), 1);
        let (_, life) = room
            .step_with_dash_buttons_lifecycle(
                &m,
                RoomInput {
                    direction: Direction::Neutral,
                    jump_held: false,
                },
                GripInput::default(),
                DashButtons::default(),
            )
            .unwrap();
        assert_eq!(life, LifecycleEvent::Active);
        assert_eq!(room.red_booster_markers().count(), 0);

        m.name = "synthetic-other-map";
        let unrelated = RoomRun::load(&m, name, checkpoint(32, 38)).unwrap();
        assert_eq!(unrelated.red_booster_markers().count(), 0);
    }
}

#[test]
fn mirror_red_booster_can_catch_a_second_bubble_midflight() {
    use strawberry_parity::{
        climb::ClimbMotion,
        movement::Direction,
        room_run::{DashButtons, DashInput, GripInput, LifecycleEvent},
    };
    let mut m = mirror_booster_and_gate_map();
    let east = &mut m.root.children[0].children[1];
    let height = east
        .attributes
        .iter_mut()
        .find(|(k, _)| *k == "height")
        .unwrap();
    height.1 = Value::Int(192);
    east.children[0].attributes[0].1 =
        Value::Text((("0".repeat(30) + "\n").repeat(22) + &"1".repeat(30)).into());
    east.children[1].children = [[32, 32], [80, 80]]
        .into_iter()
        .map(|[x, y]| Node {
            name: "booster",
            attributes: vec![
                ("x", Value::Int(x)),
                ("y", Value::Int(y)),
                ("red", Value::Bool(true)),
            ],
            children: vec![],
        })
        .collect();
    let mut room = RoomRun::load(&m, "lvl_a-01", checkpoint(272, 38)).unwrap();
    room.enable_ordinary_dash();
    let step = |room: &mut RoomRun, aim, pressed| {
        let (row, lifecycle) = room
            .step_with_dash_buttons_lifecycle(
                &m,
                RoomInput {
                    direction: if aim {
                        Direction::Right
                    } else {
                        Direction::Neutral
                    },
                    jump_held: false,
                },
                GripInput {
                    held: false,
                    motion: if aim {
                        ClimbMotion::Down
                    } else {
                        ClimbMotion::Hold
                    },
                },
                DashButtons {
                    ordinary: DashInput {
                        pressed,
                        held: pressed,
                    },
                    ..DashButtons::default()
                },
            )
            .unwrap();
        assert_eq!(lifecycle, LifecycleEvent::Active);
        assert!(row.side_exit.is_none() && !row.left_bounds);
    };
    assert_eq!(room.red_booster_markers().count(), 2);
    for _ in 0..7 {
        step(&mut room, false, false);
    }
    assert_eq!(room.red_booster_markers().count(), 1);
    step(&mut room, false, true);
    for _ in 0..4 {
        step(&mut room, true, false);
    }
    assert!(room.actor.horizontal_speed > 169.0 && room.actor.vertical.speed > 169.0);
    for _ in 0..40 {
        if room.red_booster_markers().count() == 0 {
            break;
        }
        step(&mut room, true, false);
    }
    assert_eq!(room.red_booster_markers().count(), 0);
    assert_eq!(
        (room.actor.horizontal_speed, room.actor.vertical.speed),
        (0.0, 0.0)
    );
    for _ in 0..22 {
        step(&mut room, true, false);
    }
    assert!(room.actor.horizontal_speed > 169.0 && room.actor.vertical.speed > 169.0);
}

#[test]
fn mirror_temple_return_gate_closes_only_when_cleared() {
    use strawberry_parity::{
        movement::Direction,
        room_run::{DashButtons, GripInput, SideExit},
    };
    for (name, gate_x, height) in [
        ("lvl_a-01", 8, 40),
        ("lvl_b-00", 8, 32),
        ("lvl_b-01", 8, 32),
        ("lvl_b-02", 16, 32),
    ] {
        let mut m = mirror_booster_and_gate_map();
        m.root.children[0].children[1].attributes[0].1 = Value::Text(name.into());
        m.root.children[0].children[1].children[1]
            .children
            .push(Node {
                name: "templeGate",
                attributes: vec![
                    ("x", Value::Byte(gate_x)),
                    ("y", Value::Byte(64 - height)),
                    ("height", Value::Byte(height)),
                    ("type", Value::Text("CloseBehindPlayer".into())),
                ],
                children: vec![],
            });
        let load = || {
            let mut room = RoomRun::load(&m, name, checkpoint(244, 64)).unwrap();
            room.enable_ordinary_dash();
            room
        };
        let tick = |room: &mut RoomRun, direction| {
            room.step_with_dash_buttons_lifecycle(
                &m,
                RoomInput {
                    direction,
                    jump_held: false,
                },
                GripInput::default(),
                DashButtons::default(),
            )
            .unwrap()
            .0
        };
        let mut early = load();
        assert_eq!(early.temple_passage_markers().count(), 0);
        for _ in 0..5 {
            tick(&mut early, Direction::Right);
        }
        let early_exit = (0..60).find_map(|_| tick(&mut early, Direction::Left).side_exit);
        assert_eq!(early_exit, Some(SideExit::Left));
        assert_eq!(early.temple_passage_markers().count(), 0);

        let mut late = load();
        for _ in 0..60 {
            tick(&mut late, Direction::Right);
            if late.actor.horizontal.position() > 256 + i32::from(gate_x) {
                break;
            }
            assert_eq!(late.temple_passage_markers().count(), 0);
        }
        assert_eq!(
            late.temple_passage_markers().collect::<Vec<_>>(),
            vec![[
                240 + i64::from(gate_x),
                i64::from(64 - height),
                248 + i64::from(gate_x),
                64
            ]]
        );
        for _ in 0..60 {
            assert_eq!(tick(&mut late, Direction::Left).side_exit, None);
        }
        assert_eq!(late.actor.horizontal.position(), 252 + i32::from(gate_x));
    }
}

#[test]
fn mirror_shaft_ceiling_switches_open_only_their_own_gate_and_persist() {
    use strawberry_parity::{
        climb::ClimbMotion,
        movement::Direction,
        room_run::{DashButtons, DashInput, GripInput, SideExit},
    };
    let mut m = mirror_booster_and_gate_map();
    let shaft = &mut m.root.children[0].children[0];
    shaft.attributes[0].1 = Value::Text("lvl_a-05".into());
    let switch = |x| Node {
        name: "dashSwitchV",
        attributes: vec![
            ("x", Value::Int(x)),
            ("y", Value::Int(32)),
            ("ceiling", Value::Bool(true)),
            ("persistent", Value::Bool(true)),
        ],
        children: vec![],
    };
    let gate = |x| Node {
        name: "templeGate",
        attributes: vec![
            ("x", Value::Int(x)),
            ("y", Value::Int(32)),
            ("height", Value::Int(32)),
            ("type", Value::Text("NearestSwitch".into())),
        ],
        children: vec![],
    };
    shaft.children[1].children = vec![gate(144), switch(24), gate(48), switch(160)];
    let tick = |room: &mut RoomRun, horizontal, vertical, pressed| {
        room.step_with_dash_buttons_lifecycle(
            &m,
            RoomInput {
                direction: horizontal,
                jump_held: false,
            },
            GripInput {
                held: false,
                motion: vertical,
            },
            DashButtons {
                ordinary: DashInput {
                    pressed,
                    held: pressed,
                },
                ..DashButtons::default()
            },
        )
        .unwrap()
        .0
    };
    let normal = |room: &mut RoomRun, horizontal| tick(room, horizontal, ClimbMotion::Hold, false);
    let load = |x| {
        let mut r = RoomRun::load(&m, "lvl_a-05", checkpoint(x, 64)).unwrap();
        r.enable_ordinary_dash();
        r
    };
    let closed = [
        [24, 32, 40, 40],
        [48, 32, 56, 64],
        [160, 32, 176, 40],
        [144, 32, 152, 64],
    ];
    let mut negative = load(168);
    tick(&mut negative, Direction::Left, ClimbMotion::Hold, true);
    for _ in 0..28 {
        normal(&mut negative, Direction::Neutral);
    }
    assert_eq!(
        negative.temple_passage_markers().collect::<Vec<_>>(),
        closed
    );

    for (x, contact, remaining) in [
        (
            32,
            [closed[1], closed[2], closed[3]],
            [closed[2], closed[3]],
        ),
        (
            168,
            [closed[0], closed[1], closed[3]],
            [closed[0], closed[1]],
        ),
    ] {
        let mut run = load(x);
        assert_eq!(run.temple_passage_markers().collect::<Vec<_>>(), closed);
        tick(&mut run, Direction::Neutral, ClimbMotion::Up, true);
        for _ in 0..16 {
            if run.temple_passage_markers().count() == 3 {
                break;
            }
            tick(&mut run, Direction::Neutral, ClimbMotion::Up, false);
        }
        assert_eq!(run.temple_passage_markers().collect::<Vec<_>>(), contact);
        for _ in 0..22 {
            normal(&mut run, Direction::Neutral);
        }
        assert_eq!(run.temple_passage_markers().collect::<Vec<_>>(), contact);
        normal(&mut run, Direction::Neutral);
        assert_eq!(run.temple_passage_markers().collect::<Vec<_>>(), remaining);
        if x == 168 {
            let leave = (0..100).find_map(|_| normal(&mut run, Direction::Right).side_exit);
            assert_eq!(leave, Some(SideExit::Right));
            let mut other = run.enter_side_room(&m, SideExit::Right).unwrap();
            let ret = (0..60).find_map(|_| normal(&mut other, Direction::Left).side_exit);
            assert_eq!(ret, Some(SideExit::Left));
            let again = other.enter_side_room(&m, SideExit::Left).unwrap();
            assert_eq!(
                again.temple_passage_markers().collect::<Vec<_>>(),
                remaining
            );
        }
    }
}

#[test]
fn temple_mounted_crystal_contact_uses_the_hurtbox_only_in_the_shaft() {
    use strawberry_parity::{
        movement::Direction,
        room_run::{DashButtons, GripInput, LifecycleEvent},
    };
    let mut m = mirror_booster_and_gate_map();
    let shaft = &mut m.root.children[0].children[0];
    shaft.attributes[0].1 = Value::Text("lvl_a-05".into());
    shaft.children[1].children = vec![
        Node {
            name: "swapBlock",
            attributes: vec![
                ("x", Value::Byte(80)),
                ("y", Value::Byte(56)),
                ("width", Value::Byte(16)),
                ("height", Value::Byte(16)),
            ],
            children: vec![Node {
                name: "node",
                attributes: vec![("x", Value::Byte(112)), ("y", Value::Byte(56))],
                children: vec![],
            }],
        },
        Node {
            name: "spinner",
            attributes: vec![
                ("x", Value::Byte(88)),
                ("y", Value::Byte(56)),
                ("attachToSolid", Value::Bool(true)),
            ],
            children: vec![],
        },
        Node {
            name: "player",
            attributes: vec![("x", Value::Byte(56)), ("y", Value::Byte(64))],
            children: vec![],
        },
    ];
    let run = |map: &Map<'_>, x, y| {
        let mut room = RoomRun::load(map, "lvl_a-05", checkpoint(x, y)).unwrap();
        room.enable_ordinary_dash();
        let (_, phase) = room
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
        assert_eq!(
            room.is_temple_crystal_respawn(),
            phase == LifecycleEvent::Died
        );
        phase
    };
    assert_eq!(run(&m, 88, 52), LifecycleEvent::Active);
    assert_eq!(run(&m, 88, 53), LifecycleEvent::Died);
    m.name = "not-MirrorTemple";
    assert_eq!(run(&m, 88, 53), LifecycleEvent::Active);
}

#[test]
fn temple_upward_red_flight_slides_a_narrow_corner_without_ignoring_a_ceiling() {
    use strawberry_parity::{
        climb::ClimbMotion,
        movement::Direction,
        room_run::{DashButtons, DashInput, GripInput},
    };
    for (name, width, expected) in [
        ("lvl_a-01", 4, (36, 34)),
        ("lvl_a-01", 30, (32, 35)),
        ("lvl_a-05", 4, (32, 35)),
    ] {
        let mut m = mirror_booster_and_gate_map();
        m.root.children[0].children.truncate(1);
        let shaft = &mut m.root.children[0].children[0];
        shaft.attributes[0].1 = Value::Text(name.into());
        shaft.children[1].children.truncate(1);
        let empty = "0".repeat(30);
        let ceiling = "1".repeat(width) + &"0".repeat(30 - width);
        shaft.children[0].attributes[0].1 =
            Value::Text([empty.as_str(), &empty, &ceiling, &empty].join("\n").into());
        let mut room = RoomRun::load(&m, name, checkpoint(32, 39)).unwrap();
        room.enable_ordinary_dash();
        let mut contacts = Vec::new();
        for i in 0..15 {
            room.step_with_dash_buttons_lifecycle(
                &m,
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
                        pressed: i == 2,
                        held: i == 2,
                    },
                    ..DashButtons::default()
                },
            )
            .unwrap();
            contacts.push((
                room.actor.horizontal.position(),
                room.actor.vertical.axis.position(),
            ));
        }
        assert!(
            contacts.contains(&expected),
            "{name} width {width}: {contacts:?}"
        );
        if width == 30 || name != "lvl_a-01" {
            assert!(contacts.iter().all(|&(x, y)| x == 32 && y >= 35));
        } else {
            assert!(contacts.last().is_some_and(|&(x, y)| x == 36 && y < 34));
        }
    }
}

#[test]
fn temple_north_red_cancel_reuses_the_normal_upward_dash_after_charge() {
    use strawberry_parity::{
        climb::ClimbMotion,
        movement::Direction,
        room_run::{DashButtons, DashInput, GripInput, LifecycleEvent},
    };
    for (name, y, elapsed, held_ticks, cancel_after) in [
        ("lvl_a-01", 39, 9, 1, None),
        ("lvl_a-01", 39, 10, 0, None),
        ("lvl_a-01", 39, 10, 1, Some(0)),
        ("lvl_a-01", 39, 6, 8, Some(4)),
        ("lvl_a-01", 39, 4, 8, None),
        ("lvl_a-01", 55, 10, 1, None),
        ("lvl_a-05", 39, 10, 1, None),
    ] {
        let mut m = mirror_booster_and_gate_map();
        m.root.children[0].children.truncate(1);
        let room = &mut m.root.children[0].children[0];
        room.attributes[0].1 = Value::Text(name.into());
        let entities = &mut room.children[1].children;
        entities.truncate(1);
        entities.push(Node {
            name: "booster",
            attributes: vec![
                ("red", Value::Bool(true)),
                ("x", Value::Byte(32)),
                ("y", Value::Byte(48)),
            ],
            children: vec![],
        });

        let mut room = RoomRun::load(&m, name, checkpoint(32, y)).unwrap();
        room.enable_ordinary_dash();
        let step = |room: &mut RoomRun, direction, motion, pressed, held| {
            let (_, event) = room
                .step_with_dash_buttons_lifecycle(
                    &m,
                    RoomInput {
                        direction,
                        jump_held: false,
                    },
                    GripInput {
                        held: false,
                        motion,
                    },
                    DashButtons {
                        ordinary: DashInput { pressed, held },
                        ..DashButtons::default()
                    },
                )
                .unwrap();
            assert_eq!(event, LifecycleEvent::Active);
        };
        let pos = |room: &RoomRun| {
            (
                room.actor.horizontal.position(),
                room.actor.vertical.axis.position(),
            )
        };

        step(
            &mut room,
            Direction::Neutral,
            ClimbMotion::Hold,
            false,
            false,
        );
        assert_eq!(room.red_booster_markers().count(), 1);
        step(&mut room, Direction::Right, ClimbMotion::Hold, true, true);
        for _ in 0..3 + elapsed {
            step(&mut room, Direction::Right, ClimbMotion::Hold, false, false);
        }
        let (x, y) = pos(&room);
        assert_eq!(x, 32 + 4 * elapsed);
        for now in 0..10 {
            step(
                &mut room,
                Direction::Neutral,
                ClimbMotion::Up,
                now == 0 && held_ticks > 0,
                now < held_ticks,
            );
            let expected = match cancel_after {
                Some(cancel) if now >= cancel => {
                    let rise = 4 * (now - cancel - 3).max(0);
                    (x + 4 * cancel, y - rise)
                }
                _ => (x + 4 * (now + 1), y),
            };
            assert_eq!(pos(&room), expected, "{name} age {elapsed} tick {now}");
            if cancel_after.is_some_and(|cancel| now == cancel + 4) {
                assert_eq!(room.actor.vertical.speed, -240.0);
            }
        }
        assert_eq!(room.red_booster_markers().count(), 1);
    }
}

#[test]
fn temple_stationary_crystal_accepts_contact_but_not_edge_tangency() {
    use strawberry_parity::{
        movement::Direction,
        room_run::{DashButtons, GripInput, LifecycleEvent},
    };
    let mut m = mirror_booster_and_gate_map();
    m.root.children[0].children.remove(0);
    let room = &mut m.root.children[0].children[0];
    room.attributes[1].1 = Value::Int(1696);
    room.attributes[2].1 = Value::Int(-256);
    let spinner = |x, y| Node {
        name: "spinner",
        attributes: vec![("x", Value::Int(x)), ("y", Value::Int(y))],
        children: vec![],
    };
    room.children[1].children = vec![
        spinner(88, 32),
        spinner(112, 16),
        Node {
            name: "player",
            attributes: vec![("x", Value::Int(48)), ("y", Value::Int(56))],
            children: vec![],
        },
    ];
    for (x, y, expected) in [
        (1772, -217, LifecycleEvent::Active),
        (1774, -217, LifecycleEvent::Died),
        (1808, -233, LifecycleEvent::Active),
    ] {
        let mut run = RoomRun::load(&m, "lvl_a-01", checkpoint(x, y)).unwrap();
        assert_eq!(
            run.temple_crystal_centers().collect::<Vec<_>>(),
            [[1784, -224]]
        );
        run.enable_ordinary_dash();
        let (_, actual) = run
            .step_with_dash_buttons_lifecycle(
                &m,
                RoomInput {
                    direction: Direction::Neutral,
                    jump_held: false,
                },
                GripInput::default(),
                DashButtons::default(),
            )
            .unwrap();
        assert_eq!(actual, expected);
    }
}

#[test]
fn mirror_upper_floor_switch_requires_a_downward_contact_and_retracts_the_gate() {
    use strawberry_parity::{
        climb::ClimbMotion,
        movement::Direction,
        room_run::{DashButtons, DashInput, GripInput, LifecycleEvent},
    };
    for name in ["lvl_a-08", "lvl_b-00"] {
        let mut m = mirror_booster_and_gate_map();
        let room = &mut m.root.children[0].children[0];
        room.attributes[0].1 = Value::Text(name.into());
        let nodes = &mut room.children[1].children;
        nodes.remove(0);
        nodes[0].name = "dashSwitchV";
        nodes[0].attributes = vec![
            ("x", Value::Int(148)),
            ("y", Value::Int(48)),
            ("ceiling", Value::Bool(false)),
            ("persistent", Value::Bool(true)),
        ];
        nodes[1].attributes[0].1 = Value::Int(112);
        if name == "lvl_b-00" {
            nodes.push(Node {
                name: "templeGate",
                attributes: vec![
                    ("x", Value::Int(8)),
                    ("y", Value::Int(32)),
                    ("height", Value::Int(32)),
                    ("type", Value::Text("CloseBehindPlayer".into())),
                ],
                children: vec![],
            });
        }
        let east_count = |r: &RoomRun| r.temple_passage_markers().filter(|v| v[0] != 8).count();
        let step = |run: &mut RoomRun, direction, motion, pressed| {
            let (_, phase) = run
                .step_with_dash_buttons_lifecycle(
                    &m,
                    RoomInput {
                        direction,
                        jump_held: false,
                    },
                    GripInput {
                        held: false,
                        motion,
                    },
                    DashButtons {
                        ordinary: DashInput {
                            pressed,
                            held: pressed,
                        },
                        ..DashButtons::default()
                    },
                )
                .unwrap();
            assert_eq!(phase, LifecycleEvent::Active);
        };

        let mut closed = RoomRun::load(&m, name, checkpoint(92, 64)).unwrap();
        closed.enable_ordinary_dash();
        for _ in 0..50 {
            step(&mut closed, Direction::Right, ClimbMotion::Hold, false);
        }
        assert_eq!(closed.actor.horizontal.position(), 108);
        assert_eq!(east_count(&closed), 2);

        for (x, direction, motion, pressed, opens) in [
            (154, Direction::Neutral, ClimbMotion::Down, true, true),
            (134, Direction::Neutral, ClimbMotion::Down, true, false),
            (154, Direction::Neutral, ClimbMotion::Hold, false, false),
            (154, Direction::Left, ClimbMotion::Hold, true, false),
        ] {
            let mut run = RoomRun::load(&m, name, checkpoint(x, 32)).unwrap();
            run.enable_ordinary_dash();
            for update in 0..19 {
                step(&mut run, direction, motion, pressed && update == 0);
                if east_count(&run) == 1 {
                    break;
                }
            }
            assert_eq!(east_count(&run), if opens { 1 } else { 2 });
            if opens {
                for _ in 0..22 {
                    step(&mut run, Direction::Neutral, ClimbMotion::Hold, false);
                    assert_eq!(east_count(&run), 1);
                }
                step(&mut run, Direction::Neutral, ClimbMotion::Hold, false);
                assert_eq!(east_count(&run), 0);
                for _ in 0..49 {
                    step(&mut run, Direction::Left, ClimbMotion::Hold, false);
                }
                assert!(run.actor.horizontal.position() < 108);
                assert_eq!(
                    run.temple_passage_markers().any(|rect| rect[0] == 8),
                    name == "lvl_b-00"
                );
            }
        }
    }
}

#[test]
fn mirror_central_upward_red_flight_survives_only_its_verified_room_handoff() {
    use strawberry_parity::{
        climb::ClimbMotion,
        movement::Direction,
        room_run::{DashButtons, DashInput, GripInput, LifecycleEvent, SideExit},
    };
    for (x, carries) in [(1760, true), (1752, false)] {
        let mut m = mirror_booster_and_gate_map();
        let levels = &mut m.root.children[0].children;
        for (i, room) in levels.iter_mut().enumerate() {
            room.attributes[0].1 = Value::Text(if i == 0 { "lvl_a-01" } else { "lvl_a-08" }.into());
            room.attributes[1].1 = Value::Int(1680);
            room.attributes[2].1 = Value::Int(if i == 0 { -80 } else { -224 });
            room.attributes[4].1 = Value::Int(144);
            room.children[0].attributes[0].1 = Value::Text("0".repeat(30).into());
            room.children[1].children.clear();
        }
        levels[0].children[1].children.push(Node {
            name: "booster",
            attributes: vec![
                ("x", Value::Int(x - 1680)),
                ("y", Value::Int(72)),
                ("red", Value::Bool(true)),
            ],
            children: vec![],
        });
        let mut run = RoomRun::load(&m, "lvl_a-01", checkpoint(x, -1)).unwrap();
        run.enable_ordinary_dash();
        let step = |run: &mut RoomRun, motion, pressed| {
            let (row, event) = run
                .step_with_dash_buttons_lifecycle(
                    &m,
                    RoomInput {
                        direction: Direction::Neutral,
                        jump_held: false,
                    },
                    GripInput {
                        held: false,
                        motion,
                    },
                    DashButtons {
                        ordinary: DashInput {
                            pressed,
                            held: pressed,
                        },
                        ..DashButtons::default()
                    },
                )
                .unwrap();
            assert_eq!(event, LifecycleEvent::Active);
            row
        };
        let mut crossed = false;
        for tick in 0..50 {
            if step(&mut run, ClimbMotion::Up, tick == 8).side_exit == Some(SideExit::Up) {
                run = run.enter_side_room(&m, SideExit::Up).unwrap();
                crossed = true;
                break;
            }
        }
        assert!(crossed);
        assert_eq!(run.name, "lvl_a-08");
        assert_eq!(
            run.actor.vertical.speed,
            if carries { -240.0 } else { -105.0 }
        );
        for _ in 0..if carries { 38 } else { 40 } {
            step(&mut run, ClimbMotion::Hold, false);
        }
        assert_eq!(run.actor.vertical.axis.position(), -85);
        if carries {
            for _ in 0..4 {
                step(&mut run, ClimbMotion::Hold, false);
                assert_eq!(run.actor.vertical.axis.position(), -85);
            }
            step(&mut run, ClimbMotion::Hold, false);
            assert_eq!(run.actor.vertical.axis.position(), -89);
            assert_eq!(run.actor.vertical.speed, -240.0);
        } else {
            step(&mut run, ClimbMotion::Hold, false);
            assert_ne!(run.actor.vertical.speed, -240.0);
        }
    }
}

#[test]
fn temple_a08_key_has_a_contact_boundary_and_persists_over_a_round_trip() {
    check_temple_key_round_trip("lvl_a-08", "lvl_a-12", 55, 64, (43, 64));
}

#[test]
fn temple_b04_depths_key_is_not_picked_up_below_and_persists_over_a_round_trip() {
    check_temple_key_round_trip("lvl_b-04", "lvl_b-05", 30, 39, (32, 63));
}

fn check_temple_key_round_trip(
    pickup_room: &'static str,
    adjacent_room: &'static str,
    key_y: u8,
    pickup_y: i32,
    miss: (i32, i32),
) {
    use strawberry_parity::{
        movement::Direction,
        room_run::{DashButtons, GripInput, LifecycleEvent, SideExit},
    };
    let mut m = mirror_booster_and_gate_map();
    let rooms = &mut m.root.children[0].children;
    rooms[0].attributes[0].1 = Value::Text(pickup_room.into());
    rooms[1].attributes[0].1 = Value::Text(adjacent_room.into());
    rooms[0].children[1].children = vec![Node {
        name: "key",
        attributes: vec![
            ("id", Value::Byte(4)),
            ("x", Value::Byte(32)),
            ("y", Value::Byte(key_y)),
        ],
        children: vec![],
    }];

    let step = |r: &mut RoomRun, direction| {
        let (row, event) = r
            .step_with_dash_buttons_lifecycle(
                &m,
                RoomInput {
                    direction,
                    jump_held: false,
                },
                GripInput::default(),
                DashButtons::default(),
            )
            .unwrap();
        assert_eq!(event, LifecycleEvent::Active);
        row.side_exit
    };
    let stage = |x, y| {
        let mut r = RoomRun::load(&m, pickup_room, checkpoint(x, y)).unwrap();
        r.enable_ordinary_dash();
        r
    };
    let mut miss = stage(miss.0, miss.1);
    step(&mut miss, Direction::Neutral);
    assert_eq!(miss.resort_key_count(), 0);
    assert_eq!(miss.resort_lock_markers().count(), 1);
    let mut r = stage(32, pickup_y);
    for _ in 0..5 {
        step(&mut r, Direction::Neutral);
    }
    assert_eq!(r.resort_key_count(), 1);
    assert_eq!(r.resort_lock_markers().count(), 0);
    let side = (0..160)
        .find_map(|_| step(&mut r, Direction::Right))
        .unwrap();
    assert_eq!(side, SideExit::Right);
    let mut next = r.enter_side_room(&m, side).unwrap();
    assert_eq!(next.name, adjacent_room);
    assert_eq!(next.resort_key_count(), 1);
    let side = (0..45)
        .find_map(|_| step(&mut next, Direction::Left))
        .unwrap();
    assert_eq!(side, SideExit::Left);
    let back = next.enter_side_room(&m, side).unwrap();
    assert_eq!(back.name, pickup_room);
    assert_eq!(back.resort_key_count(), 1);
    assert_eq!(back.resort_lock_markers().count(), 0);
}

#[test]
fn temple_a13_uses_the_key_before_releasing_its_collider() {
    check_temple_keyed_lock("lvl_a-08", "lvl_a-13", 139);
}

#[test]
fn temple_b06_depths_lock_consumes_its_key_before_releasing_its_collider() {
    check_temple_keyed_lock("lvl_b-04", "lvl_b-06", 123);
}

fn check_temple_keyed_lock(pickup_room: &'static str, lock_room: &'static str, passable: u8) {
    use strawberry_parity::{
        movement::Direction,
        room_run::{DashButtons, GripInput, LifecycleEvent, SideExit},
    };
    let mut m = mirror_booster_and_gate_map();
    let rooms = &mut m.root.children[0].children;
    rooms[0].attributes[0].1 = Value::Text(pickup_room.into());
    rooms[1].attributes[0].1 = Value::Text(lock_room.into());
    rooms[0].children[1].children = vec![Node {
        name: "key",
        attributes: vec![
            ("id", Value::Byte(4)),
            ("x", Value::Byte(32)),
            ("y", Value::Byte(55)),
        ],
        children: vec![],
    }];
    rooms[1].children[1].children = vec![Node {
        name: "lockBlock",
        attributes: vec![
            ("id", Value::Byte(5)),
            ("x", Value::Byte(80)),
            ("y", Value::Byte(32)),
        ],
        children: vec![],
    }];
    let tick = |r: &mut RoomRun, direction| {
        let (row, event) = r
            .step_with_dash_buttons_lifecycle(
                &m,
                RoomInput {
                    direction,
                    jump_held: false,
                },
                GripInput::default(),
                DashButtons::default(),
            )
            .unwrap();
        assert_eq!(event, LifecycleEvent::Active);
        row.side_exit
    };

    let mut without = RoomRun::load(&m, lock_room, checkpoint(282, 64)).unwrap();
    without.enable_ordinary_dash();
    for _ in 0..225 {
        assert_eq!(tick(&mut without, Direction::Right), None);
    }
    assert_eq!(without.actor.horizontal.position(), 316);
    assert_eq!(without.resort_lock_markers().count(), 1);
    assert!(!without.resort_lock_opening());

    let mut source = RoomRun::load(&m, pickup_room, checkpoint(32, 64)).unwrap();
    source.enable_ordinary_dash();
    tick(&mut source, Direction::Neutral);
    assert_eq!(source.resort_key_count(), 1);
    let side = (0..160).find_map(|_| tick(&mut source, Direction::Right));
    assert_eq!(side, Some(SideExit::Right));
    let mut with = source.enter_side_room(&m, side.unwrap()).unwrap();
    assert_eq!(with.name, lock_room);
    assert!((0..100).any(|_| {
        tick(&mut with, Direction::Right);
        with.resort_lock_opening()
    }));
    for elapsed in 1..=passable {
        assert_eq!(tick(&mut with, Direction::Right), None);
        assert_eq!(with.resort_key_count(), usize::from(elapsed < 73));
        assert_eq!(
            with.resort_lock_markers().count(),
            usize::from(elapsed < passable)
        );
        if elapsed < passable {
            assert!(with.actor.horizontal.position() <= 316);
        }
    }
    for _ in 0..82 {
        tick(&mut with, Direction::Right);
    }
    assert!(with.actor.horizontal.position() > 354);
    let side = (0..200).find_map(|_| tick(&mut with, Direction::Left));
    assert_eq!(side, Some(SideExit::Left));
    let mut back = with.enter_side_room(&m, side.unwrap()).unwrap();
    assert_eq!(back.name, pickup_room);
    assert_eq!(back.resort_key_count(), 0);
    assert_eq!(back.resort_lock_markers().count(), 0);
    let side = (0..75).find_map(|_| tick(&mut back, Direction::Right));
    assert_eq!(side, Some(SideExit::Right));
    let door = back.enter_side_room(&m, side.unwrap()).unwrap();
    assert_eq!(door.name, lock_room);
    assert_eq!(door.resort_lock_markers().count(), 0);
}

#[test]
fn temple_a12_uses_only_the_two_key_loop_boosters() {
    use strawberry_parity::{
        movement::Direction,
        room_run::{DashButtons, DashInput, GripInput, LifecycleEvent},
    };
    let mut m = mirror_booster_and_gate_map();
    let room = &mut m.root.children[0].children[0];
    room.attributes[0].1 = Value::Text("lvl_a-12".into());
    room.attributes[3].1 = Value::Int(400);
    room.attributes[4].1 = Value::Int(272);
    room.children[0].attributes[0].1 =
        Value::Text(format!("{}{}", ("0".repeat(50) + "\n").repeat(33), "1".repeat(50)).into());
    room.children[1].children = [(64, 80), (272, 168), (360, 232)]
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
        .collect();
    m.root.children[0].children.truncate(1);

    for (x, y, direction, expected) in [
        (64, 85, Direction::Right, 240.0),
        (272, 173, Direction::Left, -240.0),
    ] {
        let mut r = RoomRun::load(&m, "lvl_a-12", checkpoint(x, y)).unwrap();
        r.enable_ordinary_dash();
        assert_eq!(r.red_booster_markers().count(), 2);
        let step = |r: &mut RoomRun, direction, pressed| {
            let (_, event) = r
                .step_with_dash_buttons_lifecycle(
                    &m,
                    RoomInput {
                        direction,
                        jump_held: false,
                    },
                    GripInput::default(),
                    DashButtons {
                        ordinary: DashInput {
                            pressed,
                            held: pressed,
                        },
                        crouch: DashInput::default(),
                    },
                )
                .unwrap();
            assert_eq!(event, LifecycleEvent::Active);
        };
        for _ in 0..8 {
            step(&mut r, Direction::Neutral, false);
        }
        assert_eq!(r.red_booster_markers().count(), 1);
        step(&mut r, direction, true);
        for _ in 0..8 {
            step(&mut r, direction, false);
        }
        assert_eq!(r.actor.horizontal_speed, expected);
    }
    let mut other = RoomRun::load(&m, "lvl_a-12", checkpoint(360, 237)).unwrap();
    other.enable_ordinary_dash();
    other
        .step_with_dash_buttons_lifecycle(
            &m,
            RoomInput {
                direction: Direction::Neutral,
                jump_held: false,
            },
            GripInput::default(),
            DashButtons::default(),
        )
        .unwrap();
    assert_eq!(other.red_booster_markers().count(), 2);
}

#[test]
fn temple_depths_roof_keeps_the_clipped_diagonal_burst_until_normal_exit() {
    use strawberry_parity::{
        climb::ClimbMotion,
        movement::Direction,
        room_run::{DashButtons, DashInput, GripInput, LifecycleEvent},
    };

    let mut m = map();
    m.name = "5-MirrorTemple";
    let level = &mut m.root.children[0].children[0];
    level.attributes = vec![
        ("name", Value::Text("lvl_b-01".into())),
        ("x", Value::Int(0)),
        ("y", Value::Int(-16)),
        ("width", Value::Int(96)),
        ("height", Value::Int(64)),
    ];
    // Synthetic ceiling ends at x48; actor feet meet it at y11.
    level.children[0].attributes[0].1 = Value::Text(
        [
            "000000000000",
            "111111000000",
            "000000000000",
            "000000000000",
            "000000000000",
            "000000000000",
            "111111111111",
            "111111111111",
        ]
        .join("\n")
        .into(),
    );

    for (x, clears) in [(16, false), (17, false), (18, true)] {
        let mut r = RoomRun::load(&m, "lvl_b-01", checkpoint(x, 32)).unwrap();
        r.enable_ordinary_dash();
        for tick in 0..=14 {
            let (row, life) = r
                .step_with_dash_buttons_lifecycle(
                    &m,
                    RoomInput {
                        direction: Direction::Right,
                        jump_held: false,
                    },
                    GripInput {
                        held: false,
                        motion: ClimbMotion::Up,
                    },
                    DashButtons {
                        ordinary: DashInput {
                            pressed: tick == 0,
                            held: tick == 0,
                        },
                        ..DashButtons::default()
                    },
                )
                .unwrap();
            assert_eq!(life, LifecycleEvent::Active);
            assert!(row.side_exit.is_none());
            match tick {
                10 => assert_eq!(r.actor.vertical.speed, -169.705_63),
                11..=13 => {
                    assert_eq!(r.actor.vertical.axis.position(), 11);
                    assert_eq!(r.actor.vertical.speed, 0.0);
                    assert_eq!(r.actor.horizontal_speed, 169.705_63);
                    assert_eq!(row.motion.blocked_y, tick == 11);
                }
                14 => {
                    assert_eq!(r.actor.horizontal_speed, 113.137_085);
                    assert_eq!(
                        r.actor.vertical.axis.position(),
                        if clears { 10 } else { 11 }
                    );
                    assert_eq!(
                        r.actor.vertical.speed,
                        if clears { -84.852_81 } else { 0.0 }
                    );
                    assert_eq!(row.motion.blocked_y, !clears);
                }
                _ => {}
            }
        }
    }

    m.name = "synthetic-other-map";
    let mut unrelated = RoomRun::load(&m, "lvl_b-01", checkpoint(17, 32)).unwrap();
    unrelated.enable_ordinary_dash();
    for tick in 0..=12 {
        unrelated
            .step_with_dash_buttons_lifecycle(
                &m,
                RoomInput {
                    direction: Direction::Right,
                    jump_held: false,
                },
                GripInput {
                    held: false,
                    motion: ClimbMotion::Up,
                },
                DashButtons {
                    ordinary: DashInput {
                        pressed: tick == 0,
                        held: tick == 0,
                    },
                    ..DashButtons::default()
                },
            )
            .unwrap();
    }
    assert!(unrelated.actor.vertical.speed > 0.0);
    assert!(unrelated.actor.horizontal_speed < 169.705_63);
}

#[test]
fn temple_shelf_samples_held_launch_jump_without_changing_late_dash_inputs() {
    use strawberry_parity::{
        climb::ClimbMotion,
        movement::Direction,
        room_run::{DashButtons, DashInput, GripInput, LifecycleEvent},
    };
    let mut m = map();
    m.name = "5-MirrorTemple";
    let level = &mut m.root.children[0].children[0];
    level.attributes = vec![
        ("name", Value::Text("lvl_b-01".into())),
        ("x", Value::Int(2944)),
        ("y", Value::Int(-112)),
        ("width", Value::Int(96)),
        ("height", Value::Int(64)),
    ];
    level.children[0].attributes[0].1 =
        Value::Text((("000000000000\n").repeat(4) + &("111111111111\n").repeat(4)).into());
    let play = |m: &Map<'_>, x, keys: &[u8]| {
        let mut r = RoomRun::load(m, "lvl_b-01", checkpoint(x, -80)).unwrap();
        r.enable_ordinary_dash();
        let mut jumped = false;
        for (frame, keys) in keys.iter().copied().enumerate() {
            let (row, life) = r
                .step_with_dash_buttons_lifecycle(
                    m,
                    RoomInput {
                        direction: match keys & 3 {
                            1 => Direction::Right,
                            2 => Direction::Left,
                            _ => Direction::Neutral,
                        },
                        jump_held: keys & 4 != 0,
                    },
                    GripInput {
                        held: keys & 8 != 0,
                        motion: match keys & 48 {
                            16 => ClimbMotion::Up,
                            32 => ClimbMotion::Down,
                            _ => ClimbMotion::Hold,
                        },
                    },
                    DashButtons {
                        ordinary: DashInput {
                            pressed: frame == 0,
                            held: keys & 64 != 0,
                        },
                        ..DashButtons::default()
                    },
                )
                .unwrap();
            assert_eq!(life, LifecycleEvent::Active);
            assert!(row.side_exit.is_none());
            jumped = row.motion.jumped;
        }
        (r.actor.horizontal_speed, r.actor.vertical.speed, jumped)
    };
    for (keys, want) in [
        ([80, 80, 80, 29, 29], (260.0, -105.0, true)),
        ([80, 80, 80, 17, 29], (260.0, -105.0, true)),
        ([80, 80, 29, 29, 29], (260.0, -105.0, true)),
        ([80, 80, 80, 29, 17], (169.705_63, -169.705_63, false)),
        ([80, 80, 80, 17, 17], (169.705_63, -169.705_63, false)),
        ([80, 80, 80, 30, 30], (-260.0, -105.0, true)),
        ([80, 80, 80, 28, 28], (260.0, -105.0, true)),
        ([96, 96, 96, 45, 45], (325.0, -52.5, true)),
    ] {
        assert_eq!(play(&m, 2974, &keys), want, "{keys:?}");
    }
    assert_eq!(
        play(&m, 2974, &[80, 80, 80, 17, 17, 29]),
        (169.705_63, -169.705_63, false)
    );
    let control = [80, 80, 80, 29, 29];
    assert_eq!(play(&m, 3004, &control), (169.705_63, -169.705_63, false));
    m.name = "synthetic-other-map";
    assert_eq!(play(&m, 2974, &control), (169.705_63, -169.705_63, false));
}

#[test]
fn temple_b01b_swap_supports_an_idle_hand_without_enabling_other_rooms() {
    use strawberry_parity::{climb::ClimbMotion, movement::Direction, room_run::GripInput};

    let settle = |name: &'static str, y: i32, jump: bool| {
        let mut m = map();
        m.name = "5-MirrorTemple";
        let level = &mut m.root.children[0].children[0];
        level.attributes = vec![
            ("name", Value::Text(name.into())),
            ("x", Value::Int(0)),
            ("y", Value::Int(0)),
            ("width", Value::Int(96)),
            ("height", Value::Int(64)),
        ];
        level.children[0].attributes[0].1 = Value::Text(("000000000000\n").repeat(8).into());
        level.children.push(Node {
            name: "entities",
            attributes: vec![],
            children: vec![Node {
                name: "swapBlock",
                attributes: vec![
                    ("x", Value::Byte(32)),
                    ("y", Value::Byte(24)),
                    ("width", Value::Byte(16)),
                    ("height", Value::Byte(32)),
                ],
                children: vec![Node {
                    name: "node",
                    attributes: vec![("x", Value::Byte(64)), ("y", Value::Byte(24))],
                    children: vec![],
                }],
            }],
        });
        let mut r = RoomRun::load(&m, name, checkpoint(28, y)).unwrap();
        r.enable_ordinary_dash();
        for tick in 0..15 {
            r.step_with_lifecycle(
                &m,
                RoomInput {
                    direction: Direction::Neutral,
                    jump_held: jump && tick == 14,
                },
                GripInput {
                    held: true,
                    motion: ClimbMotion::Hold,
                },
            )
            .unwrap();
        }
        (r.actor.vertical.axis.position(), r.actor.vertical.speed)
    };

    // The feet intersect the face while the lower hand reaches its top edge.
    assert_eq!(settle("lvl_b-01b", 31, false), (31, 0.0));
    // Both hands start above the face, so the high grab still slips.
    assert!(settle("lvl_b-01b", 28, false).0 > 28);
    // The same synthetic mover in another room keeps its prior response.
    assert!(settle("lvl_b-02", 31, false).0 > 31);
    // Supporting the hand at home does not grant the extended-stop jump.
    assert!(settle("lvl_b-01b", 31, true).1 >= 0.0);
}

#[test]
fn temple_b01b_jump_uses_the_returning_swap_face_lift() {
    use strawberry_parity::{
        climb::ClimbMotion,
        movement::{Direction, PixelAxis},
        room_run::{DashButtons, DashInput, GripInput, LifecycleEvent},
    };

    let play = |direction: Direction, jump: bool| {
        let mut m = map();
        m.name = "5-MirrorTemple";
        let level = &mut m.root.children[0].children[0];
        level.attributes = vec![
            ("name", Value::Text("lvl_b-01b".into())),
            ("x", Value::Int(0)),
            ("y", Value::Int(0)),
            ("width", Value::Int(96)),
            ("height", Value::Int(64)),
        ];
        level.children[0].attributes[0].1 =
            Value::Text(("000000000000\n".repeat(7) + "111111111111\n").into());
        level.children.push(Node {
            name: "entities",
            attributes: vec![],
            children: vec![Node {
                name: "swapBlock",
                attributes: vec![
                    ("x", Value::Byte(64)),
                    ("y", Value::Byte(24)),
                    ("width", Value::Byte(16)),
                    ("height", Value::Byte(32)),
                ],
                children: vec![Node {
                    name: "node",
                    attributes: vec![("x", Value::Byte(32)), ("y", Value::Byte(24))],
                    children: vec![],
                }],
            }],
        });
        let mut run = RoomRun::load(&m, "lvl_b-01b", checkpoint(12, 56)).unwrap();
        run.enable_ordinary_dash();
        let tick = |run: &mut RoomRun, direction, grab, jump_held, dash| {
            let (tick, life) = run
                .step_with_dash_buttons_lifecycle(
                    &m,
                    RoomInput {
                        direction,
                        jump_held,
                    },
                    GripInput {
                        held: grab,
                        motion: if dash {
                            ClimbMotion::Down
                        } else {
                            ClimbMotion::Hold
                        },
                    },
                    DashButtons {
                        ordinary: DashInput {
                            pressed: dash,
                            held: dash,
                        },
                        ..DashButtons::default()
                    },
                )
                .unwrap();
            assert_eq!(life, LifecycleEvent::Active);
            assert!(tick.side_exit.is_none());
            tick.motion.jumped
        };
        tick(&mut run, Direction::Neutral, false, false, true);
        let mut reached_stop = false;
        for _ in 0..35 {
            tick(&mut run, Direction::Neutral, false, false, false);
            if run.swap_block_rectangles().next().unwrap() == ([32, 24, 48, 56], true) {
                reached_stop = true;
                break;
            }
        }
        assert!(reached_stop);
        // Stage a hand next to the synthetic left face, then let the ordinary
        // mover carry it and record its actual speed before the jump.
        run.actor.horizontal = PixelAxis::new(28);
        run.actor.vertical.axis = PixelAxis::new(31);
        run.actor.horizontal_speed = 0.0;
        run.actor.vertical.speed = 0.0;
        for _ in 0..75 {
            tick(&mut run, Direction::Neutral, true, false, false);
            let ([left, _, _, _], holding) = run.swap_block_rectangles().next().unwrap();
            if !holding && left >= 37 {
                assert_eq!(i64::from(run.actor.horizontal.position()), left - 4);
                break;
            }
        }
        let ([left, _, _, _], holding) = run.swap_block_rectangles().next().unwrap();
        assert!(!holding && (37..40).contains(&left));
        let jumped = tick(&mut run, direction, true, jump, false);
        (jumped, run.actor.horizontal_speed, run.actor.vertical.speed)
    };

    assert_eq!(play(Direction::Neutral, false), (false, 0.0, 0.0));
    let (jumped, horizontal, vertical) = play(Direction::Left, true);
    assert!(jumped && (-130.0..-80.0).contains(&horizontal));
    assert_eq!(vertical, -105.0);
    assert_eq!(play(Direction::Right, true), (true, 0.0, -105.0));
}

fn temple_b02_booster_fixture() -> Map<'static> {
    let mut m = mirror_booster_and_gate_map();
    let rooms = &mut m.root.children[0].children;
    rooms.truncate(1);
    let room = &mut rooms[0];
    room.attributes = vec![
        ("name", Value::Text("lvl_b-02".into())),
        ("x", Value::Int(0)),
        ("y", Value::Int(0)),
        ("width", Value::Int(320)),
        ("height", Value::Int(520)),
    ];
    room.children[0].attributes[0].1 =
        Value::Text(format!("{}{}", ("0".repeat(40) + "\n").repeat(64), "1".repeat(40)).into());
    room.children[1].children = [(72, 448), (72, 136), (248, 136), (300, 136)]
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
        .collect();

    m
}

#[test]
fn temple_b02_keeps_the_lower_booster_hit_and_off_center_miss() {
    use strawberry_parity::{
        movement::Direction,
        room_run::{DashButtons, GripInput, LifecycleEvent},
    };
    let m = temple_b02_booster_fixture();

    for (x, y, caught) in [(72, 408, true), (90, 408, false)] {
        let mut r = RoomRun::load(&m, "lvl_b-02", checkpoint(x, y)).unwrap();
        r.enable_ordinary_dash();
        assert!(r
            .red_booster_markers()
            .any(|rect| rect == [64, 440, 80, 456]));
        let mut launched = false;
        for _ in 0..52 {
            let (row, event) = r
                .step_with_dash_buttons_lifecycle(
                    &m,
                    RoomInput {
                        direction: Direction::Neutral,
                        jump_held: false,
                    },
                    GripInput::default(),
                    DashButtons::default(),
                )
                .unwrap();
            assert_eq!(event, LifecycleEvent::Active);
            assert!(row.side_exit.is_none());
            if r.actor.horizontal_speed == 240.0 {
                launched = true;
                break;
            }
        }
        assert_eq!(launched, caught);
        assert_eq!(r.red_booster_markers().count(), 2 + usize::from(!caught));
    }
}

#[test]
fn temple_b02_upward_flight_chains_the_two_measured_upper_boosters() {
    use strawberry_parity::{
        climb::ClimbMotion,
        movement::Direction,
        room_run::{DashButtons, GripInput, LifecycleEvent},
    };
    let m = temple_b02_booster_fixture();
    let mut r = RoomRun::load(&m, "lvl_b-02", checkpoint(72, 408)).unwrap();
    r.enable_ordinary_dash();
    let second = [64, 128, 80, 144];
    let third = [240, 128, 256, 144];
    assert!(r
        .red_booster_markers()
        .eq([[64, 440, 80, 456], second, third]));
    let mut caught_second = false;
    let mut caught_third = false;
    let mut departed_third = false;
    for _ in 0..225 {
        let before = r.actor;
        let (row, event) = r
            .step_with_dash_buttons_lifecycle(
                &m,
                RoomInput {
                    direction: if caught_second {
                        Direction::Right
                    } else {
                        Direction::Neutral
                    },
                    jump_held: false,
                },
                GripInput {
                    held: false,
                    motion: if caught_second {
                        ClimbMotion::Hold
                    } else {
                        ClimbMotion::Up
                    },
                },
                DashButtons::default(),
            )
            .unwrap();
        assert_eq!(event, LifecycleEvent::Active);
        assert!(row.side_exit.is_none());
        if !caught_second && !r.red_booster_markers().any(|rect| rect == second) {
            assert_eq!(before.vertical.speed, -240.0);
            assert_eq!(r.actor.horizontal.position(), 72);
            caught_second = true;
        }
        if !caught_third && !r.red_booster_markers().any(|rect| rect == third) {
            assert!(caught_second);
            assert_eq!(before.horizontal_speed, 240.0);
            assert_eq!(r.actor.vertical.axis.position(), 143);
            caught_third = true;
        }
        if caught_third && r.actor.horizontal.position() > 248 && r.actor.horizontal_speed == 240.0
        {
            departed_third = true;
            break;
        }
    }
    assert!(caught_second && caught_third && departed_third);
}

#[test]
fn temple_b02_turns_the_measured_red_flight_up_only_on_the_center_press() {
    use strawberry_parity::{
        climb::ClimbMotion,
        movement::Direction,
        room_run::{DashButtons, DashInput, GripInput, LifecycleEvent},
    };
    let m = temple_b02_booster_fixture();
    for (x, press, turns) in [(140, true, false), (156, false, false), (156, true, true)] {
        let mut r = RoomRun::load(&m, "lvl_b-02", checkpoint(72, 110)).unwrap();
        r.enable_ordinary_dash();
        let mut reached = false;
        for _ in 0..100 {
            let at_upper = !r
                .red_booster_markers()
                .any(|rect| rect == [64, 128, 80, 144]);
            let (_, event) = r
                .step_with_dash_buttons_lifecycle(
                    &m,
                    RoomInput {
                        direction: if at_upper {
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
            assert_eq!(event, LifecycleEvent::Active);
            if r.actor.horizontal.position() == x && r.actor.horizontal_speed == 240.0 {
                reached = true;
                break;
            }
        }
        assert!(reached, "cannot stage the measured horizontal flight");
        let y = r.actor.vertical.axis.position();
        for tick in 0..10 {
            let pressed = press && tick == 0;
            let (_, event) = r
                .step_with_dash_buttons_lifecycle(
                    &m,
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
                            pressed,
                            held: pressed,
                        },
                        crouch: DashInput::default(),
                    },
                )
                .unwrap();
            assert_eq!(event, LifecycleEvent::Active);
        }
        if turns {
            assert_eq!(r.actor.horizontal.position(), x);
            assert_eq!(r.actor.vertical.speed, -240.0);
            assert!(r.actor.vertical.axis.position() < y);
        } else {
            assert_eq!(r.actor.vertical.axis.position(), y);
            assert_eq!(r.actor.horizontal_speed, 240.0);
        }
    }
}

#[test]
fn temple_b11_ceiling_gate_keeps_its_measured_delay_and_contact() {
    temple_depths_ceiling_gate_checks("lvl_b-11");
}

#[test]
fn temple_b13_ceiling_gate_keeps_its_measured_delay_and_contact() {
    temple_depths_ceiling_gate_checks("lvl_b-13");
}

fn temple_depths_ceiling_gate_checks(name: &str) {
    use strawberry_parity::{
        climb::ClimbMotion,
        movement::Direction,
        room_run::{DashButtons, DashInput, GripInput, LifecycleEvent},
    };
    let mut m = mirror_booster_and_gate_map();
    let rooms = &mut m.root.children[0].children;
    rooms.truncate(1);
    let room = &mut rooms[0];
    room.attributes = vec![
        ("name", Value::Text(name.into())),
        ("x", Value::Int(0)),
        ("y", Value::Int(0)),
        ("width", Value::Int(128)),
        ("height", Value::Int(104)),
    ];
    room.children[0].attributes[0].1 =
        Value::Text(format!("{}{}", ("0".repeat(16) + "\n").repeat(12), "1".repeat(16)).into());
    room.children[1].children = vec![
        Node {
            name: "dashSwitchV",
            attributes: vec![
                ("x", Value::Int(24)),
                ("y", Value::Int(48)),
                ("ceiling", Value::Bool(true)),
                ("persistent", Value::Bool(true)),
            ],
            children: vec![],
        },
        Node {
            name: "templeGate",
            attributes: vec![
                ("x", Value::Int(96)),
                ("y", Value::Int(56)),
                ("height", Value::Int(40)),
                ("type", Value::Text("NearestSwitch".into())),
            ],
            children: vec![],
        },
    ];

    for (x, press, works) in [
        (32, true, true),
        (14, true, false),
        (50, true, false),
        (32, false, false),
    ] {
        let mut run = RoomRun::load(&m, name, checkpoint(x, 96)).unwrap();
        run.enable_ordinary_dash();
        let gate_present = |r: &RoomRun| r.temple_passage_markers().any(|rect| rect[0] == 96);
        assert!(run
            .temple_passage_markers()
            .eq([[24, 48, 40, 56], [96, 56, 104, 96]]));
        let tick = |r: &mut RoomRun, first| {
            let (row, life) = r
                .step_with_dash_buttons_lifecycle(
                    &m,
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
                            pressed: first,
                            held: first,
                        },
                        ..DashButtons::default()
                    },
                )
                .unwrap();
            assert_eq!(life, LifecycleEvent::Active);
            assert!(row.side_exit.is_none());
        };
        let mut hit = false;
        for i in 0..28 {
            tick(&mut run, press && i == 0);
            if !run.temple_passage_markers().any(|rect| rect[0] == 24) {
                hit = true;
                break;
            }
        }
        assert_eq!(hit, works);
        assert!(gate_present(&run));
        for _ in 0..22 {
            tick(&mut run, false);
            assert!(gate_present(&run));
        }
        tick(&mut run, false);
        assert_eq!(gate_present(&run), !works);
    }
}

#[test]
fn temple_b13_loads_measured_center_and_upper_crystals_only() {
    use strawberry_parity::{
        movement::Direction,
        room_run::{DashButtons, GripInput, LifecycleEvent},
    };
    let mut m = mirror_booster_and_gate_map();
    let rooms = &mut m.root.children[0].children;
    rooms.truncate(1);
    let room = &mut rooms[0];
    room.attributes = vec![
        ("name", Value::Text("lvl_b-13".into())),
        ("x", Value::Int(4480)),
        ("y", Value::Int(-96)),
        ("width", Value::Int(320)),
        ("height", Value::Int(280)),
    ];
    room.children[0].attributes[0].1 = Value::Text(("0".repeat(40) + "\n").repeat(35).into());
    room.children[1].children = [
        (160, 176),
        (160, 192),
        (160, 208),
        (184, 112),
        (184, 120),
        (296, 136),
    ]
    .into_iter()
    .map(|(x, y)| Node {
        name: "spinner",
        attributes: vec![("x", Value::Int(x)), ("y", Value::Int(y))],
        children: vec![],
    })
    .collect();
    room.children[1].children.push(Node {
        name: "player",
        attributes: vec![("x", Value::Int(8)), ("y", Value::Int(232))],
        children: vec![],
    });

    for (x, y, expected) in [
        (4640, 82, LifecycleEvent::Died),
        (4640, 102, LifecycleEvent::Died),
        (4640, 122, LifecycleEvent::Died),
        (4629, 122, LifecycleEvent::Died),
        (4628, 122, LifecycleEvent::Active),
        (4620, 102, LifecycleEvent::Active),
        (4660, 102, LifecycleEvent::Active),
        (4653, 18, LifecycleEvent::Died),
        (4652, 18, LifecycleEvent::Active),
        (4653, 32, LifecycleEvent::Died),
        (4652, 32, LifecycleEvent::Active),
        (4653, 38, LifecycleEvent::Active),
        (4675, 32, LifecycleEvent::Died),
        (4676, 32, LifecycleEvent::Active),
    ] {
        let mut r = RoomRun::load(&m, "lvl_b-13", checkpoint(x, y)).unwrap();
        r.enable_ordinary_dash();
        assert!(r.temple_crystal_centers().eq([
            [4640, 80],
            [4640, 96],
            [4640, 112],
            [4664, 16],
            [4664, 24]
        ]));
        let (_, actual) = r
            .step_with_dash_buttons_lifecycle(
                &m,
                RoomInput {
                    direction: Direction::Neutral,
                    jump_held: false,
                },
                GripInput::default(),
                DashButtons::default(),
            )
            .unwrap();
        assert_eq!(actual, expected, "contact at ({x}, {y})");
    }
}

#[test]
fn temple_b03_first_crystal_edges_and_three_boosters_are_scoped() {
    use strawberry_parity::{
        movement::Direction,
        room_run::{DashButtons, GripInput, LifecycleEvent},
    };
    let mut m = mirror_booster_and_gate_map();
    let rooms = &mut m.root.children[0].children;
    rooms.truncate(1);
    let room = &mut rooms[0];
    room.attributes = vec![
        ("name", Value::Text("lvl_b-03".into())),
        ("x", Value::Int(3520)),
        ("y", Value::Int(-648)),
        ("width", Value::Int(320)),
        ("height", Value::Int(184)),
    ];
    room.children[0].attributes[0].1 =
        Value::Text(format!("{}{}", ("0".repeat(40) + "\n").repeat(21), "1".repeat(40)).into());
    room.children[1].children = [
        ("player", 312, 168),
        ("spinner", 216, 168),
        ("spinner", 168, 144),
        ("spinner", 200, 168),
        ("spinner", 304, 24),
        ("spinner", 304, 40),
        ("spinner", 304, 56),
        ("booster", 144, 144),
        ("booster", 32, 112),
        ("booster", 184, 32),
        ("booster", 200, 32),
    ]
    .into_iter()
    .map(|(name, x, y)| {
        let mut attributes = vec![("x", Value::Int(x)), ("y", Value::Int(y))];
        if name == "booster" {
            attributes.push(("red", Value::Bool(true)));
        }
        Node {
            name,
            attributes,
            children: vec![],
        }
    })
    .collect();
    let begin = |x, y| {
        let mut r = RoomRun::load(&m, "lvl_b-03", checkpoint(x, y)).unwrap();
        r.enable_ordinary_dash();
        assert!(r.temple_crystal_centers().eq([
            [3736, -480],
            [3688, -504],
            [3824, -624],
            [3824, -608]
        ]));
        assert!(r.red_booster_markers().eq([
            [3656, -512, 3672, -496],
            [3544, -544, 3560, -528],
            [3696, -624, 3712, -608],
        ]));
        r
    };
    let step = |r: &mut RoomRun| {
        r.step_with_dash_buttons_lifecycle(
            &m,
            RoomInput {
                direction: Direction::Neutral,
                jump_held: false,
            },
            GripInput::default(),
            DashButtons::default(),
        )
        .unwrap()
        .1
    };
    for (x, y, expected) in [
        (3747, -479, LifecycleEvent::Died),
        (3748, -479, LifecycleEvent::Active),
        (3699, -500, LifecycleEvent::Died),
        (3700, -500, LifecycleEvent::Active),
        (3812, -609, LifecycleEvent::Active),
        (3816, -609, LifecycleEvent::Died),
    ] {
        assert_eq!(
            step(&mut begin(x, y)),
            expected,
            "initial contact at ({x}, {y})"
        );
    }
    let first = [3656, -512, 3672, -496];
    let second = [3544, -544, 3560, -528];
    let third = [3696, -624, 3712, -608];
    for (x, y, anchor, expected) in [
        (3664, -531, first, true),
        (3650, -515, first, false),
        (3552, -566, second, true),
        (3573, -566, second, false),
        (3704, -646, third, true),
        (3725, -646, third, false),
    ] {
        let mut r = begin(x, y);
        let caught = (0..35).any(|_| {
            assert_eq!(step(&mut r), LifecycleEvent::Active);
            !r.red_booster_markers().any(|marker| marker == anchor)
        });
        assert_eq!(caught, expected, "booster catch from ({x}, {y})");
    }
}

#[test]
fn temple_b04_loads_only_the_measured_lower_crystal_pair() {
    use strawberry_parity::{
        movement::Direction,
        room_run::{DashButtons, GripInput, LifecycleEvent},
    };
    let mut m = mirror_booster_and_gate_map();
    m.root.children[0].children.truncate(1);
    let room = &mut m.root.children[0].children[0];
    room.attributes = vec![
        ("name", Value::Text("lvl_b-04".into())),
        ("x", Value::Int(3840)),
        ("y", Value::Int(-744)),
        ("width", Value::Int(320)),
        ("height", Value::Int(216)),
    ];
    room.children[0].attributes[0].1 = Value::Text(
        format!(
            "{}{}",
            ("0".repeat(40)
                + "
")
            .repeat(26),
            "1".repeat(40)
        )
        .into(),
    );
    room.children[1].children = [(144, 136), (176, 136), (144, 120), (176, 120)]
        .into_iter()
        .map(|(x, y)| Node {
            name: "spinner",
            attributes: vec![("x", Value::Int(x)), ("y", Value::Int(y))],
            children: vec![],
        })
        .chain([Node {
            name: "player",
            attributes: vec![("x", Value::Int(120)), ("y", Value::Int(200))],
            children: vec![],
        }])
        .collect();
    for (x, y, expected) in [
        (3990, -595, LifecycleEvent::Died),
        (3995, -600, LifecycleEvent::Died),
        (4005, -599, LifecycleEvent::Died),
        (4010, -594, LifecycleEvent::Died),
        (4000, -600, LifecycleEvent::Active),
        (4000, -620, LifecycleEvent::Active),
    ] {
        let mut r = RoomRun::load(&m, "lvl_b-04", checkpoint(x, y)).unwrap();
        r.enable_ordinary_dash();
        assert!(r.temple_crystal_centers().eq([[3984, -608], [4016, -608]]));
        let (_, actual) = r
            .step_with_dash_buttons_lifecycle(
                &m,
                RoomInput {
                    direction: Direction::Neutral,
                    jump_held: false,
                },
                GripInput::default(),
                DashButtons::default(),
            )
            .unwrap();
        assert_eq!(actual, expected, "contact from ({x}, {y})");
    }
}

#[test]
fn temple_b06_selects_the_measured_west_booster() {
    check_temple_west_booster("lvl_b-06", 4160, (304, 88), -313, &[-24]);
}

#[test]
fn temple_b19_selects_the_measured_first_red_booster() {
    check_temple_west_booster("lvl_b-19", 5248, (136, 96), -306, &[-20, 20]);
}

#[test]
fn temple_b19_selects_the_measured_second_red_booster() {
    check_temple_west_booster("lvl_b-19", 5248, (488, 96), -306, &[-20, 20]);
}

fn check_temple_west_booster(
    room_name: &str,
    room_x: i32,
    anchor: (i32, i32),
    start_y: i32,
    misses: &[i32],
) {
    use strawberry_parity::{
        movement::Direction,
        room_run::{DashButtons, GripInput, LifecycleEvent},
    };
    let mut m = mirror_booster_and_gate_map();
    m.root.children[0].children.truncate(1);
    let columns = ((anchor.0 + 40 + 7) / 8).max(40);
    let room = &mut m.root.children[0].children[0];
    room.attributes = vec![
        ("name", Value::Text(room_name.into())),
        ("x", Value::Int(room_x)),
        ("y", Value::Int(-376)),
        ("width", Value::Int(columns * 8)),
        ("height", Value::Int(184)),
    ];
    let empty = format!("{}\n", "0".repeat(columns as usize)).repeat(22);
    room.children[0].attributes[0].1 = Value::Text((empty + &"1".repeat(columns as usize)).into());
    room.children[1].children = [anchor, (anchor.0, anchor.1 + 36), (anchor.0 + 24, anchor.1)]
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
        .collect();
    let (x, y) = (room_x + anchor.0, -376 + anchor.1);
    let (mx, my) = (i64::from(x), i64::from(y));
    for (x, expected) in
        std::iter::once((x, true)).chain(misses.iter().map(|offset| (x + offset, false)))
    {
        let mut r = RoomRun::load(&m, room_name, checkpoint(x, start_y)).unwrap();
        r.enable_ordinary_dash();
        assert!(r
            .red_booster_markers()
            .eq([[mx - 8, my - 8, mx + 8, my + 8]]));
        let caught = (0..32).any(|_| {
            let (_, phase) = r
                .step_with_dash_buttons_lifecycle(
                    &m,
                    RoomInput {
                        direction: Direction::Neutral,
                        jump_held: false,
                    },
                    GripInput::default(),
                    DashButtons::default(),
                )
                .unwrap();
            assert_eq!(phase, LifecycleEvent::Active);
            r.red_booster_markers().count() == 0
        });
        assert_eq!(caught, expected, "west booster observation from x={x}");
    }
}

#[test]
fn temple_b07_loads_only_the_measured_basin_entrance_crystal() {
    use strawberry_parity::{
        movement::Direction,
        room_run::{DashButtons, GripInput, LifecycleEvent},
    };
    let mut m = mirror_booster_and_gate_map();
    m.root.children[0].children.truncate(1);
    let room = &mut m.root.children[0].children[0];
    room.attributes = vec![
        ("name", Value::Text("lvl_b-07".into())),
        ("x", Value::Int(3520)),
        ("y", Value::Int(-904)),
        ("width", Value::Int(320)),
        ("height", Value::Int(256)),
    ];
    room.children[0].attributes[0].1 = Value::Text(
        format!(
            "{}{}",
            ("0".repeat(40)
                + "
")
            .repeat(31),
            "1".repeat(40)
        )
        .into(),
    );
    room.children[1].children = [(232, 200), (232, 184), (224, 184)]
        .into_iter()
        .map(|(x, y)| Node {
            name: "spinner",
            attributes: vec![("x", Value::Int(x)), ("y", Value::Int(y))],
            children: vec![],
        })
        .chain([Node {
            name: "player",
            attributes: vec![("x", Value::Int(312)), ("y", Value::Int(192))],
            children: vec![],
        }])
        .collect();
    for (x, y, expected) in [
        (3760, -690, LifecycleEvent::Died),
        (3763, -696, LifecycleEvent::Died),
        (3760, -682, LifecycleEvent::Active),
        (3706, -672, LifecycleEvent::Active),
    ] {
        let mut r = RoomRun::load(&m, "lvl_b-07", checkpoint(x, y)).unwrap();
        r.enable_ordinary_dash();
        assert!(r.temple_crystal_centers().eq([[3752, -704]]));
        let (_, actual) = r
            .step_with_dash_buttons_lifecycle(
                &m,
                RoomInput {
                    direction: Direction::Neutral,
                    jump_held: false,
                },
                GripInput::default(),
                DashButtons::default(),
            )
            .unwrap();
        assert_eq!(actual, expected, "contact from ({x}, {y})");
    }
}

#[test]
fn city_late_zip_carries_only_the_verified_right_grab() {
    use strawberry_parity::{climb::ClimbMotion, movement::Direction, room_run::GripInput};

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
        let mut map = map();
        map.name = map_name;
        let level = &mut map.root.children[0].children[0];
        level.attributes = vec![
            ("name", Value::Text(room_name.into())),
            ("x", Value::Int(0)),
            ("y", Value::Int(0)),
            ("width", Value::Int(128)),
            ("height", Value::Int(144)),
        ];
        level.children[0].attributes[0].1 =
            Value::Text(("0000000000000000\n".repeat(13) + "1111111111111111\n").into());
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
