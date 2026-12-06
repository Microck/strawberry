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
