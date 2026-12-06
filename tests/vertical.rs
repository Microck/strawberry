use strawberry_parity::{
    movement::PixelAxis,
    vertical::{JumpInput, NormalVertical},
};

const DT: f32 = 1.0 / 60.0;

#[test]
fn short_and_held_jumps_land_on_the_same_floor() {
    fn jump(hold: u32) -> i32 {
        let mut actor = NormalVertical::new(PixelAxis::new(0), 0.0);
        let mut apex = 0;
        let mut landings = 0;
        for tick in 0..75 {
            let result = actor
                .step(
                    JumpInput {
                        pressed: tick == 0,
                        held: tick < hold,
                    },
                    DT,
                    |y| y > 0,
                )
                .unwrap();
            assert_eq!(result.jumped, tick == 0);
            if result.blocked {
                landings += 1;
                assert_eq!(actor.axis.position(), 0);
                assert_eq!(actor.axis.remainder().to_bits(), 0.0_f32.to_bits());
                assert_eq!(actor.speed.to_bits(), 0.0_f32.to_bits());
            }
            apex = apex.min(actor.axis.position());
        }
        assert_eq!(landings, 1);
        assert_eq!(actor.axis.position(), 0);
        apex
    }
    assert!(jump(10) < jump(1));
}

#[test]
fn ground_grace_expiring_prevents_air_jump() {
    for delay in [2, 10] {
        let mut actor = NormalVertical::new(PixelAxis::new(0), 0.0);
        actor.step(JumpInput::default(), DT, |y| y > 0).unwrap();
        for _ in 0..delay {
            actor.step(JumpInput::default(), DT, |_| false).unwrap();
        }
        let jump = actor
            .step(
                JumpInput {
                    pressed: true,
                    held: true,
                },
                DT,
                |_| false,
            )
            .unwrap();
        assert_eq!(jump.jumped, delay == 2);
    }
}

#[test]
fn invalid_step_does_not_change_actor() {
    let mut actor = NormalVertical::new(PixelAxis::new(0), 0.0);
    let initial = actor;
    for dt in [0.0, -0.5, f32::NAN, f32::INFINITY] {
        assert!(actor.step(JumpInput::default(), dt, |_| panic!()).is_none());
        assert_eq!(actor, initial);
    }
}
