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

fn temple_c10_test_map(name: &'static str, pair: &[(i32, i32, i32)]) -> Map<'static> {
    let mut m = map();
    m.name = "5-MirrorTemple";
    let level = &mut m.root.children[0].children[0];
    level.attributes = vec![
        ("name", Value::Text(name.into())),
        ("x", Value::Int(-48)),
        ("y", Value::Int(-24)),
        ("width", Value::Int(160)),
        ("height", Value::Int(64)),
    ];
    level.children[0].attributes[0].1 = Value::Text(
        format!(
            "{}{}",
            "00000000000000000000\n".repeat(5),
            "11111111111111111111"
        )
        .into(),
    );
    let mut entities = vec![Node {
        name: "templeGate",
        attributes: vec![
            ("type", Value::Text("TouchSwitches".into())),
            ("x", Value::Int(136)),
            ("y", Value::Int(8)),
            ("height", Value::Int(32)),
        ],
        children: vec![],
    }];
    entities.extend(pair.iter().map(|&(id, x, y)| Node {
        name: "touchSwitch",
        attributes: vec![
            ("id", Value::Int(id)),
            ("x", Value::Int(x)),
            ("y", Value::Int(y)),
        ],
        children: vec![],
    }));
    level.children.push(Node {
        name: "entities",
        attributes: vec![],
        children: entities,
    });
    m
}

fn step_temple_c10(run: &mut RoomRun, m: &Map<'_>, input: u8) {
    run.step_with_lifecycle(m, RoomInput::from_code(input).unwrap(), Default::default())
        .unwrap();
}

#[test]
fn temple_c10_two_ordinary_switches_open_after_both_waits_and_reload_is_closed() {
    // This second switch only just overlaps both hurtbox axes at entry.
    // The overlap is strict but outside a circular radius of 15.
    let m = temple_c10_test_map("lvl_c-10", &[(3, 32, 34), (9, 96, 52)]);
    let fresh = || RoomRun::load(&m, "lvl_c-10", checkpoint(-40, 16)).unwrap();
    let mut run = fresh();
    let closed = [88, -16, 96, 16];
    assert_eq!(run.temple_passage_markers().next(), Some(closed));
    for _ in 0..120 {
        step_temple_c10(&mut run, &m, b'2');
        if run.actor.horizontal.position() + 48 > 77 {
            break;
        }
    }
    assert!(run.actor.horizontal.position() + 48 > 77);
    for _ in 0..44 {
        assert_eq!(run.temple_passage_markers().next(), Some(closed));
        step_temple_c10(&mut run, &m, b'0');
    }
    assert_eq!(run.temple_passage_markers().next(), Some(closed));
    step_temple_c10(&mut run, &m, b'0');
    assert_eq!(run.temple_passage_markers().next(), None);
    for _ in 0..120 {
        step_temple_c10(&mut run, &m, b'2');
        if run.actor.horizontal.position() > 96 {
            break;
        }
    }
    assert!(run.actor.horizontal.position() > 96);
    assert_eq!(fresh().temple_passage_markers().next(), Some(closed));
}

#[test]
fn temple_c10_tangent_omitted_malformed_and_foreign_bindings_do_not_open() {
    type Case = (&'static str, &'static [(i32, i32, i32)], bool);
    let cases: &[Case] = &[
        ("lvl_c-10", &[(3, 32, 34), (9, 96, 53)], true),
        ("lvl_c-10", &[(3, 32, 34)], true),
        ("lvl_c-10", &[(3, 32, 34), (3, 96, 34)], true),
        ("lvl_c-10", &[(3, 32, 34), (9, 160, 34)], true),
        ("lvl_c-10", &[(3, 32, 34), (9, 32, 34)], true),
        ("lvl_c-10", &[(3, 32, 34), (9, 96, 34), (10, 118, 34)], true),
        ("lvl_c-11", &[(3, 32, 34), (9, 96, 34)], false),
    ];
    for &(name, pair, expected_solid) in cases {
        let m = temple_c10_test_map(name, pair);
        let mut run = RoomRun::load(&m, name, checkpoint(-40, 16)).unwrap();
        for _ in 0..120 {
            if run.actor.horizontal.position() + 48 > 99 {
                break;
            }
            step_temple_c10(&mut run, &m, b'2');
        }
        assert!(run.actor.horizontal.position() + 48 > 99);
        for _ in 0..60 {
            step_temple_c10(&mut run, &m, b'0');
        }
        assert_eq!(
            run.temple_passage_markers().next().is_some(),
            expected_solid,
            "{name} {pair:?}"
        );
        if expected_solid {
            for _ in 0..100 {
                step_temple_c10(&mut run, &m, b'2');
            }
            assert_eq!(run.actor.horizontal.position(), 84, "{name} {pair:?}");
        }
    }
}
