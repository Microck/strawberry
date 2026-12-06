use strawberry_parity::movement::{normal_horizontal_speed, Direction, RunContext};

fn assert_oracle(data: &str) -> usize {
    let mut count = 0;
    for line in data.lines().filter(|line| !line.starts_with('#')) {
        let [speed, dir, flags, delta, expected]: [&str; 5] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let bits = |s| u32::from_str_radix(s, 16).unwrap();
        let flags: u32 = flags.parse().unwrap();
        let dir = match dir {
            "-1" => Direction::Left,
            "0" => Direction::Neutral,
            "1" => Direction::Right,
            _ => panic!("unexpected input direction"),
        };
        let ctx = RunContext {
            grounded: flags & 1 != 0,
            ducking: flags & 2 != 0,
            cold_core: flags & 4 != 0,
            holding: flags & 8 != 0,
            in_space: flags & 16 != 0,
        };
        let got = normal_horizontal_speed(
            f32::from_bits(bits(speed)),
            dir,
            ctx,
            f32::from_bits(bits(delta)),
        )
        .to_bits();
        assert_eq!(got, bits(expected), "oracle row {line}; got {got:08x}");
        count += 1;
    }
    count
}

#[test]
fn matches_pinned_source_oracle_samples_bit_for_bit() {
    let n = assert_oracle(include_str!("oracles/horizontal-source.tsv"));
    assert_eq!(n, 768);
}

#[test]
#[ignore = "requires privately generated complete source-oracle table"]
fn matches_complete_local_source_oracle() {
    let p = std::env::var_os("STRAWBERRY_HORIZONTAL_ORACLE").expect("set the oracle file path");
    assert_eq!(assert_oracle(&std::fs::read_to_string(p).unwrap()), 4992);
}

#[test]
fn pixel_carry_uses_even_ties_in_both_directions() {
    use strawberry_parity::movement::PixelAxis;
    for sign in [-1, 1] {
        let mut axis = PixelAxis::new(10);
        assert_eq!(axis.advance(sign as f32 * 0.5), Some(0));
        assert_eq!(axis.advance(sign as f32 * 1.0), Some(sign * 2));
        assert_eq!(axis.position(), 10 + sign * 2);
        assert_eq!(axis.advance(sign as f32 * 0.5), Some(0));
        assert_eq!(axis.position(), 10 + sign * 2);
    }
}

#[test]
fn invalid_pixel_integration_leaves_the_axis_unchanged() {
    use strawberry_parity::movement::PixelAxis;
    let mut axis = PixelAxis::new(i32::MAX);
    assert_eq!(axis.advance(0.25), Some(0));
    let before = axis;
    for movement in [1.0, f32::NAN, f32::INFINITY, f32::MAX] {
        assert_eq!(axis.advance(movement), None);
        assert_eq!(axis, before);
    }
    assert_eq!(axis.advance(-1.0), Some(-1));
}

#[test]
fn restored_carry_can_change_the_next_pixel() {
    use strawberry_parity::movement::PixelAxis;
    let mut axis = PixelAxis::from_snapshot(25, -0.125).unwrap();
    assert_eq!(axis.advance(0.625), Some(0));
    assert_eq!(axis.remainder(), 0.5);
    assert_eq!(axis.advance(0.125), Some(1));
    assert_eq!(axis.position(), 26);
    assert_eq!(axis.remainder(), -0.375);
    assert!(PixelAxis::from_snapshot(25, 0.5001).is_none());
    assert!(PixelAxis::from_snapshot(25, f32::NAN).is_none());
}

#[test]
fn sweep_stops_before_thin_wall_and_clears_carry() {
    use strawberry_parity::movement::{AxisMove, PixelAxis};
    for sign in [-1, 1] {
        let mut a = PixelAxis::from_snapshot(0, sign as f32 * 0.25).unwrap();
        let mut scanned = Vec::new();
        assert_eq!(
            a.advance_until_blocked(sign as f32 * 6.0, |p| {
                scanned.push(p);
                p == sign * 3
            }),
            Some(AxisMove {
                moved: sign * 2,
                blocked: true,
            })
        );
        assert_eq!(scanned, vec![sign, sign * 2, sign * 3]);
        assert_eq!(a.position(), sign * 2);
        assert_eq!(a.remainder().to_bits(), 0.0_f32.to_bits());
    }
}

#[test]
fn sweep_without_contact_matches_unobstructed_integration() {
    use strawberry_parity::movement::PixelAxis;
    let mut a = PixelAxis::new(0);
    let mut b = a;
    for movement in [0.5, 1.0, -0.75, -0.5, 3.125] {
        let contact = a.advance_until_blocked(movement, |_| false).unwrap();
        assert!(!contact.blocked);
        assert_eq!(Some(contact.moved), b.advance(movement));
        assert_eq!(a, b);
    }
}

#[test]
fn invalid_or_subpixel_sweeps_do_not_probe_terrain() {
    use strawberry_parity::movement::{AxisMove, PixelAxis};
    let mut a = PixelAxis::new(i32::MAX);
    assert_eq!(
        a.advance_until_blocked(0.5, |_| panic!("subpixel step must not probe")),
        Some(AxisMove {
            moved: 0,
            blocked: false
        })
    );
    let snapshot = a;
    for movement in [0.5, -4098.0, f32::NAN] {
        assert_eq!(
            a.advance_until_blocked(movement, |_| panic!("invalid step must not probe")),
            None
        );
        assert_eq!(a, snapshot);
    }
}
