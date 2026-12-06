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
