use strawberry_parity::map::{self, Value};

fn short(v: &mut Vec<u8>, i: u16) {
    v.extend(i.to_le_bytes());
}
fn text(v: &mut Vec<u8>, s: &str) {
    assert!(s.len() < 128);
    v.push(s.len() as u8);
    v.extend(s.as_bytes());
}

fn prefix() -> Vec<u8> {
    let mut v = Vec::new();
    text(&mut v, "CELESTE MAP");
    text(&mut v, "synthetic");
    short(&mut v, 4);
    for s in ["Map", "levels", "level", "property"] {
        text(&mut v, s);
    }
    v
}

fn example() -> Vec<u8> {
    let mut v = prefix();
    short(&mut v, 0);
    v.push(0);
    short(&mut v, 1);
    short(&mut v, 1);
    v.push(0);
    short(&mut v, 1);
    short(&mut v, 2);
    v.push(8);
    for (tag, payload) in [
        (0, vec![1]),
        (1, vec![255]),
        (2, (-4i16).to_le_bytes().to_vec()),
        (3, 70_000i32.to_le_bytes().to_vec()),
        (4, 0.125f32.to_le_bytes().to_vec()),
        (5, vec![1, 0]),
        (6, vec![2, 0xc3, 0xa9]),
        (7, vec![4, 0, 3, b'a', 2, b'b']),
    ] {
        short(&mut v, 3);
        v.push(tag);
        v.extend(payload);
    }
    short(&mut v, 0);
    v
}

#[test]
fn nested_map_preserves_scalar_and_string_encodings() {
    let bytes = example();
    let m = map::decode(&bytes).unwrap();
    assert_eq!(m.name, "synthetic");
    let r = &m.root.children[0].children[0];
    assert_eq!(r.name, "level");
    assert_eq!(
        r.attributes.iter().map(|(_, x)| x).collect::<Vec<_>>(),
        vec![
            &Value::Bool(true),
            &Value::Byte(255),
            &Value::Short(-4),
            &Value::Int(70_000),
            &Value::Float(0.125),
            &Value::Text("levels".into()),
            &Value::Text("é".into()),
            &Value::Text("aaabb".into())
        ]
    );
}

#[test]
fn rejects_every_truncated_prefix_and_trailing_data() {
    let mut bytes = example();
    for n in 0..bytes.len() {
        assert!(
            map::decode(&bytes[..n]).is_err(),
            "accepted truncated prefix {n}"
        );
    }
    bytes.push(0);
    assert_eq!(
        map::decode(&bytes).unwrap_err().reason,
        "trailing data after root node"
    );
}

#[test]
fn bounds_bad_index_and_excessive_depth() {
    let mut bytes = prefix();
    let offset = bytes.len();
    short(&mut bytes, 10);
    bytes.push(0);
    short(&mut bytes, 0);
    assert_eq!(map::decode(&bytes).unwrap_err().offset, offset + 2);
    let mut bytes = prefix();
    for _ in 0..70 {
        short(&mut bytes, 0);
        bytes.push(0);
        short(&mut bytes, 1);
    }
    short(&mut bytes, 0);
    bytes.push(0);
    short(&mut bytes, 0);
    assert_eq!(
        map::decode(&bytes).unwrap_err().reason,
        "maximum nesting depth exceeded"
    );
}

#[test]
fn command_reads_a_synthetic_map() {
    let p = std::env::temp_dir().join(format!("strawberry-{}-map.bin", std::process::id()));
    std::fs::write(&p, example()).unwrap();
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_strawberry-parity"))
        .arg("map-info")
        .arg(&p)
        .output();
    std::fs::remove_file(p).unwrap();
    let result = result.unwrap();
    assert!(result.status.success());
    assert_eq!(
        String::from_utf8(result.stdout).unwrap(),
        "synthetic: 1 room records (Map)\n"
    );
}

#[test]
fn room_replay_command_reports_motion_and_validates_whole_script() {
    let mut v = Vec::new();
    text(&mut v, "CELESTE MAP");
    text(&mut v, "synthetic");
    short(&mut v, 9);
    for s in [
        "Map", "levels", "level", "name", "x", "y", "width", "height", "lvl_test",
    ] {
        text(&mut v, s);
    }
    for i in 0..2 {
        short(&mut v, i);
        v.push(0);
        short(&mut v, 1);
    }
    short(&mut v, 2);
    v.push(5);
    short(&mut v, 3);
    v.push(5);
    short(&mut v, 8);
    for (idx, value) in [(4, 0), (5, 0), (6, 64), (7, 64)] {
        short(&mut v, idx);
        v.extend([1, value]);
    }
    short(&mut v, 0);
    let prefix = format!("strawberry-{}-room-cli", std::process::id());
    let p = std::env::temp_dir().join(format!("{prefix}.bin"));
    let input = std::env::temp_dir().join(format!("{prefix}.txt"));
    std::fs::write(&p, v).unwrap();
    let run = |script: &[u8]| {
        std::fs::write(&input, script).unwrap();
        std::process::Command::new(env!("CARGO_BIN_EXE_strawberry-parity"))
            .arg("replay-room")
            .arg(&p)
            .args(["lvl_test", "20", "20", "0", "0"])
            .arg(&input)
            .output()
            .unwrap()
    };
    let good = run(b"222\r\n");
    let bad = run(b"222?");
    std::fs::remove_file(p).unwrap();
    std::fs::remove_file(input).unwrap();
    assert!(good.status.success());
    let actual = String::from_utf8(good.stdout).unwrap();
    assert_eq!(actual.lines().count(), 4);
    assert!(actual.lines().next().unwrap().ends_with("\tgrounded\texit"));
    assert!(actual.lines().nth(1).unwrap().starts_with("1\t20\t20\t"));
    assert_eq!(bad.status.code(), Some(2));
    assert!(bad.stdout.is_empty());
    assert!(String::from_utf8(bad.stderr)
        .unwrap()
        .contains("invalid input at tick 4"));
}

/// One level node whose only attribute is a run-length string (tag 7) with
/// the given little-endian byte count and raw payload.
fn run_length_map(count: i16, payload: &[u8]) -> (Vec<u8>, usize) {
    let mut v = prefix();
    for name in 0..2 {
        short(&mut v, name);
        v.push(0);
        short(&mut v, 1);
    }
    short(&mut v, 2);
    v.push(1);
    short(&mut v, 3);
    v.push(7);
    v.extend(count.to_le_bytes());
    let after_count = v.len();
    v.extend(payload);
    short(&mut v, 0);
    (v, after_count)
}

#[test]
fn rejects_odd_and_negative_run_length_byte_counts() {
    let payload = [2, b'a', 1, b'b', 3, b'c'];
    for count in [1, 3, 5, -1, -2, -6, i16::MIN] {
        let (bytes, after_count) = run_length_map(count, &payload);
        let error = map::decode(&bytes).unwrap_err();
        assert_eq!(
            error.reason, "invalid run-length string byte count",
            "count {count}"
        );
        assert_eq!(error.offset, after_count, "count {count}");
    }
    let (bytes, _) = run_length_map(6, &payload);
    let m = map::decode(&bytes).unwrap();
    assert_eq!(
        m.root.children[0].children[0].attributes[0].1,
        Value::Text("aabccc".into())
    );
}

#[test]
fn decodes_non_ascii_run_length_characters() {
    let payload = [3, 0xe9, 1, b'-', 2, 0xff, 1, 0xa0];
    let (bytes, _) = run_length_map(payload.len() as i16, &payload);
    let m = map::decode(&bytes).unwrap();
    let level = &m.root.children[0].children[0];
    assert_eq!(level.attributes[0].0, "property");
    assert_eq!(
        level.attributes[0].1,
        Value::Text("\u{e9}\u{e9}\u{e9}-\u{ff}\u{ff}\u{a0}".into())
    );
}

/// One level node whose only attribute uses `tag` followed by `payload`.
fn attribute_map(tag: u8, payload: &[u8]) -> Vec<u8> {
    let mut v = prefix();
    for name in 0..2 {
        short(&mut v, name);
        v.push(0);
        short(&mut v, 1);
    }
    short(&mut v, 2);
    v.push(1);
    short(&mut v, 3);
    v.push(tag);
    v.extend(payload);
    short(&mut v, 0);
    v
}

fn reason(bytes: &[u8]) -> &'static str {
    map::decode(bytes).unwrap_err().reason
}

#[test]
fn rejects_bad_headers_and_oversized_tables() {
    let mut bytes = Vec::new();
    text(&mut bytes, "CELESTE MAQ");
    text(&mut bytes, "synthetic");
    assert_eq!(reason(&bytes), "incorrect map signature");
    assert_eq!(map::decode(&bytes).unwrap_err().offset, 12);

    let mut bytes = Vec::new();
    text(&mut bytes, "CELESTE MAP");
    text(&mut bytes, "synthetic");
    short(&mut bytes, 1000);
    assert_eq!(reason(&bytes), "lookup table count exceeds remaining file");

    let mut bytes = prefix();
    short(&mut bytes, 0);
    bytes.push(0);
    short(&mut bytes, u16::MAX);
    assert_eq!(reason(&bytes), "child count exceeds remaining file");

    let mut bytes = prefix();
    short(&mut bytes, 4);
    bytes.push(0);
    short(&mut bytes, 0);
    assert_eq!(reason(&bytes), "string table index out of bounds");

    assert_eq!(
        reason(&vec![0; map::MAX_MAP_BYTES + 1]),
        "map size limit exceeded"
    );
}

#[test]
fn decodes_multi_byte_inline_string_lengths() {
    // 200 = 0b1_1001000: low seven bits with the continuation bit, then 1.
    let mut payload = vec![0xc8, 0x01];
    payload.extend([b'x'; 200]);
    let bytes = attribute_map(6, &payload);
    let m = map::decode(&bytes).unwrap();
    assert_eq!(
        m.root.children[0].children[0].attributes[0].1,
        Value::Text("x".repeat(200).into())
    );
}

#[test]
fn rejects_bad_inline_strings_and_unknown_encodings() {
    // A fifth length byte above 7 would need more than 32 bits.
    for last in [8, 0x7f, 0x80, 0xff] {
        let bytes = attribute_map(6, &[0x80, 0x80, 0x80, 0x80, last]);
        assert_eq!(reason(&bytes), "string length overflow", "byte {last}");
    }
    assert_eq!(reason(&attribute_map(6, &[2, 0xc3, 0x28])), "invalid UTF-8");
    for tag in [8, 9, 0xff] {
        let bytes = attribute_map(tag, &[]);
        let error = map::decode(&bytes).unwrap_err();
        assert_eq!(error.reason, "unknown attribute encoding", "tag {tag}");
        assert_eq!(error.offset, bytes.len() - 2, "tag {tag}");
    }
}
