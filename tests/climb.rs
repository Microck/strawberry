use strawberry_parity::{
    climb::{AttachedClimb, ClimbContact, ClimbMotion},
    movement::PixelAxis,
};

const DT: f32 = 0.0166667;
const WALL: ClimbContact = ClimbContact {
    grounded: false,
    upward_blocked: false,
    slips_if_idle: false,
    wall_below: true,
};

#[test]
fn grab_slows_incoming_motion_and_delays_climbing() {
    let a = AttachedClimb::begin(PixelAxis::new(0), 75.0, 100.0).unwrap();
    assert_eq!(a.speed, 15.0);
    let mut a = AttachedClimb::begin(PixelAxis::new(30), 0.0, 110.0).unwrap();
    for _ in 0..5 {
        assert!(
            !a.step(ClimbMotion::Up, WALL, DT, |_| false)
                .unwrap()
                .blocked
        );
        assert_eq!(a.axis.position(), 30);
        assert_eq!(a.stamina, 110.0);
    }
    a.step(ClimbMotion::Up, WALL, DT, |_| false).unwrap();
    assert!(a.speed < -15.0 && a.stamina < 110.0);
    for _ in 0..4 {
        a.step(ClimbMotion::Up, WALL, DT, |_| false).unwrap();
    }
    assert_eq!(a.speed, -45.0);
    assert!(a.axis.position() < 30);
}

#[test]
fn down_costs_no_stamina_and_ground_does_not_accumulate_hold_cost() {
    let mut a = AttachedClimb::begin(PixelAxis::new(30), 0.0, 100.0).unwrap();
    for _ in 0..20 {
        a.step(ClimbMotion::Down, WALL, DT, |_| false).unwrap();
    }
    assert_eq!(a.stamina, 100.0);
    assert_eq!(a.speed, 80.0);
    for _ in 0..10 {
        a.step(
            ClimbMotion::Hold,
            ClimbContact {
                grounded: true,
                ..WALL
            },
            DT,
            |_| true,
        )
        .unwrap();
    }
    assert_eq!(a.stamina, 110.0 - 10.0 * DT);
    assert_eq!(a.speed, 0.0);
}

#[test]
fn idle_slip_requires_support_below_and_failed_step_keeps_snapshot() {
    let mut a = AttachedClimb::begin(PixelAxis::new(0), 0.0, 0.1).unwrap();
    for _ in 0..10 {
        a.step(
            ClimbMotion::Hold,
            ClimbContact {
                slips_if_idle: true,
                wall_below: false,
                ..WALL
            },
            DT,
            |_| false,
        )
        .unwrap();
    }
    assert_eq!(a.speed, 0.0);
    let b = a;
    assert!(a.step(ClimbMotion::Up, WALL, f32::NAN, |_| true).is_none());
    assert_eq!(a, b);
    assert!(
        a.step(ClimbMotion::Hold, WALL, DT, |_| false)
            .unwrap()
            .exhausted
    );
}
