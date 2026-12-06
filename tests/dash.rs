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
