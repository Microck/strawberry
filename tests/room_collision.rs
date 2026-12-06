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
