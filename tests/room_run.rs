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
        children: vec![spawn(24), spawn(8)],
    });
    let cases = [(-24, -24), (-8, -8), (-16, -8)];
    for (entry, expected) in cases {
        let mut run = RoomRun::load(&m, "lvl_test", checkpoint(entry, 24)).unwrap();
        run.actor = checkpoint(-31, 24);
        run.enable_spike_respawn(&m).unwrap();
        assert_eq!(run.spike_respawn_point(), Some([expected, 24]));
    }
    assert!(RoomRun::single_spawn(&m, "lvl_test").is_err());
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
fn no_node_checkpoint_redirects_remain_outside_the_preview() {
    let m = redirect_map(false);
    let mut run = RoomRun::load(&m, "lvl_test", checkpoint(-28, 24)).unwrap();
    run.enable_ordinary_dash();
    run.enable_spike_respawn(&m).unwrap();
    assert_eq!(run.spike_respawn_point(), None);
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
