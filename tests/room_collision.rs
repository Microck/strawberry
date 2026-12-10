use strawberry_parity::{
    locomotion::{CollisionProbe, NormalLocomotion},
    map::{Node, Value},
    movement::{Direction, PixelAxis},
    room_collision::RoomCollision,
    vertical::{JumpInput, NormalVertical},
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

fn room(width: i32) -> Node<'static> {
    node(
        "level",
        vec![("width", Value::Byte(64)), ("height", Value::Byte(80))],
        vec![node(
            "entities",
            vec![],
            vec![node(
                "jumpThru",
                vec![
                    ("x", Value::Byte(16)),
                    ("y", Value::Short(40)),
                    ("width", Value::Int(width)),
                ],
                vec![],
            )],
        )],
    )
}

#[test]
fn one_way_blocks_only_downward_crossing_from_above() {
    use CollisionProbe::{Down, Ground, Horizontal, Up};
    let world = RoomCollision::from_room(&room(8)).unwrap();
    assert_eq!(world.one_way_count(), 1);
    assert!(world.blocks_standing(Ground, 20, 41));
    assert!(world.blocks_standing(Down, 20, 41));
    assert!(!world.blocks_standing(Up, 20, 41));
    assert!(!world.blocks_standing(Horizontal, 20, 41));
    assert!(!world.blocks_standing(Down, 20, 42));
    assert!(!world.blocks_standing(Down, 12, 41));
    assert!(!world.blocks_standing(Down, 28, 41));
    assert!(world.blocks_standing(Down, 13, 41));
    assert!(RoomCollision::from_room(&room(0)).is_err());
    assert!(RoomCollision::from_room(&room(i32::MAX)).is_err());
}

#[test]
fn actor_ascends_through_platform_then_lands_on_top() {
    let world = RoomCollision::from_room(&room(8)).unwrap();
    let mut actor = NormalLocomotion {
        horizontal: PixelAxis::new(20),
        horizontal_speed: 0.0,
        vertical: NormalVertical::new(PixelAxis::new(47), -160.0),
    };
    let mut land = false;
    let mut crossed = false;
    for _ in 0..60 {
        let step = actor
            .step_with_collision(
                Direction::Neutral,
                JumpInput::default(),
                0.0166667,
                |probe, x, y| world.blocks_standing(probe, x, y),
            )
            .unwrap();
        assert!(!step.blocked_x);
        if actor.vertical.axis.position() < 40 {
            crossed = true;
        }
        if step.blocked_y {
            assert!(crossed);
            assert_eq!(actor.vertical.axis.position(), 40);
            assert!(!land);
            land = true;
        }
    }
    assert!(land);
    assert_eq!(actor.vertical.axis.position(), 40);
}

#[test]
fn upward_platform_assist_uses_the_collider_without_resetting_speed() {
    let world = RoomCollision::from_room(&room(8)).unwrap();
    let mut actor = NormalLocomotion {
        horizontal: PixelAxis::new(20),
        horizontal_speed: 0.0,
        vertical: NormalVertical::new(PixelAxis::new(43), -85.0),
    };
    let mut without = actor;
    let dt = 0.0166667;
    let input = JumpInput::default();
    let tick = actor
        .step_with_collision(Direction::Neutral, input, dt, |p, x, y| {
            world.blocks_standing(p, x, y)
        })
        .unwrap();
    without
        .step(Direction::Neutral, input, dt, |_, _| false)
        .unwrap();
    assert!(!tick.blocked_y);
    assert_eq!(actor.vertical.speed, without.vertical.speed);
    assert_eq!(actor.vertical.axis.position(), 41);
    assert_eq!(without.vertical.axis.position(), 42);
}

#[test]
fn intact_bridge_uses_plank_widths_and_skips_starts_inside_the_gap() {
    use CollisionProbe::{Down, Horizontal, Up};
    let mut level = room(8);
    let point = |x| node("node", vec![("x", Value::Int(x))], vec![]);
    let bridge = node(
        "bridge",
        vec![
            ("x", Value::Byte(8)),
            ("y", Value::Byte(24)),
            ("width", Value::Int(40)),
        ],
        vec![point(28), point(39)],
    );
    level.children[0].children.push(bridge);
    let world = RoomCollision::from_room(&level).unwrap();
    assert_eq!(
        world.one_way_spans().collect::<Vec<_>>(),
        [(16, 24, 40), (8, 24, 24), (24, 32, 24), (40, 48, 24)]
    );
    assert!(world.blocks_standing(Down, 34, 25));
    assert!(!world.blocks_standing(Down, 36, 25));
    assert!(world.blocks_standing(Down, 37, 25));
    assert!(!world.blocks_standing(Up, 45, 25));
    assert!(!world.blocks_standing(Horizontal, 45, 25));

    let b = &mut level.children[0].children[1];
    b.children.pop();
    assert!(RoomCollision::from_room(&level).is_err());
}

#[test]
fn resort_ending_roof_is_a_two_pixel_full_solid() {
    use CollisionProbe::{Down, Ground, Horizontal, Up};
    let mut level = room(8);
    let entities = &mut level.children[0];
    entities.children.clear();
    entities.children.push(node(
        "resortRoofEnding",
        vec![
            ("x", Value::Byte(16)),
            ("y", Value::Byte(40)),
            ("width", Value::Byte(16)),
        ],
        vec![],
    ));
    let world = RoomCollision::from_room(&level).unwrap();
    assert_eq!(world.one_way_count(), 0);
    assert!(!world.blocks_standing(Down, 24, 40));
    assert!(world.blocks_standing(Ground, 24, 41));
    assert!(world.blocks_standing(Down, 24, 41));
    assert!(world.blocks_standing(Up, 24, 52));
    assert!(!world.blocks_standing(Up, 24, 53));
    assert!(world.blocks_standing(Horizontal, 13, 49));
    assert!(!world.blocks_standing(Horizontal, 12, 49));
    assert!(!world.blocks_standing(Horizontal, 36, 49));

    level.children[0].children[0].attributes[2].1 = Value::Byte(0);
    assert!(RoomCollision::from_room(&level).is_err());
}

fn fixed_bridge(x: Value<'static>, y: Value<'static>, width: Value<'static>) -> Node<'static> {
    let mut level = room(8);
    level.children[0].children = vec![node(
        "bridgeFixed",
        vec![("x", x), ("y", y), ("width", width)],
        vec![],
    )];
    level
}

#[test]
fn fixed_bridge_is_a_single_static_eight_pixel_full_solid() {
    use CollisionProbe::{Down, Ground, Horizontal, Up};
    let world = RoomCollision::from_room(&fixed_bridge(
        Value::Byte(16),
        Value::Byte(40),
        Value::Byte(16),
    ))
    .unwrap();
    assert_eq!(world.one_way_count(), 0);
    assert!(!world.blocks_standing(Down, 24, 40));
    assert!(world.blocks_standing(Ground, 24, 41));
    assert!(world.blocks_standing(Down, 24, 41));
    assert!(world.blocks_standing(Up, 24, 58));
    assert!(!world.blocks_standing(Up, 24, 59));
    assert!(world.blocks_standing(Horizontal, 13, 49));
    assert!(!world.blocks_standing(Horizontal, 12, 49));
    assert!(world.blocks_standing(Horizontal, 35, 49));
    assert!(!world.blocks_standing(Horizontal, 36, 49));
}

#[test]
fn fixed_bridge_rejects_bad_dimensions_and_overflow() {
    use Value::{Byte, Float, Int};
    for (x, y, width) in [
        (Byte(16), Byte(40), Byte(0)),
        (Byte(16), Byte(40), Int(-1)),
        (Int(i32::MAX), Byte(40), Byte(1)),
        (Byte(16), Int(i32::MAX - 7), Byte(16)),
        (Byte(16), Byte(40), Float(f32::NAN)),
    ] {
        assert!(RoomCollision::from_room(&fixed_bridge(x, y, width)).is_err());
    }
    let mut missing = fixed_bridge(Byte(16), Byte(40), Byte(16));
    missing.children[0].children[0].attributes.pop();
    assert!(RoomCollision::from_room(&missing).is_err());
}
