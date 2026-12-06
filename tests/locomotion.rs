use strawberry_parity::{
    locomotion::NormalLocomotion,
    movement::{Direction, PixelAxis},
    vertical::{JumpInput, NormalVertical},
};

fn actor(vy: f32) -> NormalLocomotion {
    NormalLocomotion {
        horizontal: PixelAxis::new(0),
        horizontal_speed: 0.0,
        vertical: NormalVertical::new(PixelAxis::new(0), vy),
    }
}

#[test]
fn grounded_jump_adds_directional_boost_before_integration() {
    let dt = 1.0 / 60.0;
    for (direction, sign) in [(Direction::Left, -1), (Direction::Right, 1)] {
        let mut a = actor(0.0);
        let row = a
            .step(
                direction,
                JumpInput {
                    pressed: true,
                    held: true,
                },
                dt,
                |_, y| y > 0,
            )
            .unwrap();
        assert!(row.before_move_grounded && row.jumped);
        assert_eq!(a.horizontal.position(), sign);
        assert_eq!(a.vertical.axis.position(), -2);
        assert_eq!(a.horizontal_speed, sign as f32 * (1000.0 * dt + 40.0));
    }
}

#[test]
fn vertical_collision_queries_post_horizontal_position() {
    let mut a = actor(60.0);
    a.horizontal_speed = 60.0;
    let mut probes = Vec::new();
    let row = a
        .step(
            Direction::Right,
            JumpInput::default(),
            1.0 / 60.0,
            |x, y| {
                probes.push((x, y));
                x == 1 && y > 0
            },
        )
        .unwrap();
    assert_eq!(probes, [(0, 1), (1, 0), (1, 1)]);
    assert!(!row.before_move_grounded && !row.blocked_x && row.blocked_y);
    assert_eq!(a.horizontal.position(), 1);
    assert_eq!(a.vertical.axis.position(), 0);
    assert_eq!(a.vertical.speed, 0.0);
}

#[test]
fn linux_airborne_profile_does_not_change_source_oracle_precision() {
    let dt = 0.0166667_f32;
    let speed = 60.03_f32;
    let mut a = actor(-20.0);
    a.horizontal_speed = speed;
    let source = strawberry_parity::movement::normal_horizontal_speed(
        speed,
        Direction::Right,
        Default::default(),
        dt,
    );
    a.step(Direction::Right, JumpInput::default(), dt, |_, _| false)
        .unwrap();
    // A synthetic state chosen to distinguish the two rounding paths.
    assert_eq!(a.horizontal_speed.to_bits(), 0x428dba09);
    assert_ne!(a.horizontal_speed.to_bits(), source.to_bits());
}

#[test]
fn rejected_vertical_motion_does_not_commit_horizontal_motion() {
    let mut a = actor(0.0);
    a.vertical.axis = PixelAxis::new(i32::MIN);
    let initial = a;
    let mut tried_horizontal = false;
    assert!(a
        .step(
            Direction::Right,
            JumpInput {
                pressed: true,
                held: true
            },
            1.0 / 60.0,
            |x, y| {
                tried_horizontal |= x == 1;
                x == 0 && y > i32::MIN
            },
        )
        .is_none());
    assert!(tried_horizontal);
    assert_eq!(a, initial);
}
