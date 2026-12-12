//! Geometry-only scope guard for the standalone first C-side Old Site probe.
use strawberry_parity::{
    map::{Map, Node, Value},
    room_run::RoomRun,
};

pub(super) const ERROR: &str = "--old-site-c-dream requires the scoped authored first C room";
// Internal compatibility check for one known installed map, not a security or
// authenticity check. Decode and independently validate the used local roles.
const INSTALLED_FORMAT: (usize, u64) = (21_728, 0x2e64_1a1a_7640_d360);

fn fingerprint(source: &[u8]) -> (usize, u64) {
    let value = source.iter().fold(0xcbf2_9ce4_8422_2325, |h, byte| {
        (h ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    (source.len(), value)
}

fn integer(node: &Node<'_>, key: &str) -> Option<i32> {
    let mut fields = node.attributes.iter().filter(|(k, _)| *k == key);
    let value = match &fields.next()?.1 {
        Value::Byte(n) => i32::from(*n),
        Value::Short(n) => i32::from(*n),
        Value::Int(n) => *n,
        _ => return None,
    };
    fields.next().is_none().then_some(value)
}

fn one<'m, 'a, I: Iterator<Item = &'m Node<'a>>>(mut nodes: I) -> Result<&'m Node<'a>, String>
where
    'a: 'm,
{
    let first = nodes.next().ok_or(ERROR)?;
    if nodes.next().is_some() {
        return Err(ERROR.into());
    }
    Ok(first)
}

fn actors_fit(nodes: &[Node<'_>], width: i32, height: i32) -> bool {
    let mut counts = [0; 7];
    let mut ids = Vec::new();
    for entity in nodes {
        let (kind, has_width, has_height) = match entity.name {
            "player" => (0, true, false),
            "dreamBlock" => (1, true, true),
            "spikesLeft" => (2, false, true),
            "spikesUp" => (3, true, false),
            "spikesDown" => (4, true, false),
            "goldenBerry" => (5, false, false),
            "hanginglamp" => (6, false, true),
            _ => return false,
        };
        let (Some(id), Some(x), Some(y)) = (
            integer(entity, "id"),
            integer(entity, "x"),
            integer(entity, "y"),
        ) else {
            return false;
        };
        let extent_matches = |key, needs_value, limit| {
            if needs_value {
                integer(entity, key).is_some_and(|n| n > 0 && n <= limit)
            } else {
                !entity.attributes.iter().any(|(k, _)| *k == key)
            }
        };
        if !entity.children.is_empty()
            || id < 0
            || ids.contains(&id)
            || !(0..width).contains(&x)
            || !(0..height).contains(&y)
            || !extent_matches("width", has_width, width - x)
            || !extent_matches("height", has_height, height - y)
            || entity.attributes.iter().any(|(key, value)| {
                *key == "oneUse" || (*key == "fastMoving" && !matches!(value, Value::Bool(false)))
            })
        {
            return false;
        }
        ids.push(id);
        counts[kind] += 1;
    }
    counts == [2, 2, 2, 1, 1, 1, 1]
}

pub(super) fn qualify(
    source: &[u8],
    map: &Map<'_>,
    room: &str,
    spawn: [i32; 2],
) -> Result<(), String> {
    if fingerprint(source) != INSTALLED_FORMAT
        || map.name != "2X-OldSite"
        || room != "lvl_00"
        || RoomRun::spawn_at(map, room, 0).ok() != Some(spawn)
        || RoomRun::spawn_at(map, room, 2).is_ok()
        || endpoint(spawn[0], spawn[1]) != Ok(false)
    {
        return Err(ERROR.into());
    }
    let alternate = RoomRun::spawn_at(map, room, 1).map_err(|_| ERROR)?;
    if alternate[0] <= spawn[0] || alternate[1] >= spawn[1] {
        return Err(ERROR.into());
    }
    let levels = one(map.root.children.iter().filter(|g| g.name == "levels"))?;
    let level = one(levels.children.iter().filter(|n| {
        n.name == "level"
            && n.attributes
                .iter()
                .any(|(k, v)| *k == "name" && matches!(v, Value::Text(value) if value == room))
    }))?;
    let actors = one(level.children.iter().filter(|g| g.name == "entities"))?;
    let triggers = one(level.children.iter().filter(|g| g.name == "triggers"))?;
    let [Some(x), Some(y), Some(width), Some(height)] =
        ["x", "y", "width", "height"].map(|k| integer(level, k))
    else {
        return Err(ERROR.into());
    };
    if !triggers.children.is_empty()
        || !actors_fit(&actors.children, width, height)
        || x >= -156
        || y >= -72
        || x.checked_add(width).is_none_or(|right| right <= 44)
        || y.checked_add(height).is_none_or(|bottom| bottom <= 100)
    {
        return Err(ERROR.into());
    }
    Ok(())
}

pub(super) fn endpoint(x: i32, feet: i32) -> Result<bool, String> {
    // At most an ordinary update's overshoot can reach these hard bounds.
    // Reject rather than draw a pose outside the verified geometry envelope.
    if !(-152..=40).contains(&x) || !(-68..=100).contains(&feet) || (x <= -102 && feet <= 63) {
        return Err("Old Site C preview exceeded the supported approach".into());
    }
    Ok(x <= -140 || x >= 36 || feet <= -56 || feet >= 96 || (x <= -98 && feet <= 68))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn input_identifier_reads_every_byte() {
        assert_eq!(fingerprint(b""), (0, 0xcbf2_9ce4_8422_2325));
        assert_eq!(fingerprint(b"foobar"), (6, 0x8594_4171_f739_67e8));
        assert_ne!(fingerprint(b"foobar"), fingerprint(b"foobax"));
        assert_ne!(fingerprint(b"foobar"), fingerprint(b"foobarr"));
    }

    fn synthetic_roles() -> Vec<Node<'static>> {
        [
            ("player", true, false),
            ("player", true, false),
            ("dreamBlock", true, true),
            ("dreamBlock", true, true),
            ("spikesLeft", false, true),
            ("spikesLeft", false, true),
            ("spikesUp", true, false),
            ("spikesDown", true, false),
            ("goldenBerry", false, false),
            ("hanginglamp", false, true),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (name, w, h))| {
            let mut attributes = vec![
                ("id", Value::Int(100 + i as i32)),
                ("x", Value::Byte(20)),
                ("y", Value::Byte(20)),
            ];
            attributes.extend(w.then_some(("width", Value::Byte(8))));
            attributes.extend(h.then_some(("height", Value::Byte(8))));
            Node {
                name,
                attributes,
                children: Vec::new(),
            }
        })
        .collect()
    }

    #[test]
    fn typed_roles_fail_closed_in_a_synthetic_layout() {
        assert!(actors_fit(&synthetic_roles(), 64, 64));
        for n in 0..6 {
            let mut m = synthetic_roles();
            match n {
                0 => m[2].attributes.push(("oneUse", Value::Bool(true))),
                1 => m[2].attributes.push(("width", Value::Byte(4))),
                2 => m[6].attributes.push(("height", Value::Text("bad".into()))),
                3 => m[5].name = "unknownActor",
                4 => m[3].children.push(Node {
                    name: "node",
                    attributes: vec![],
                    children: vec![],
                }),
                5 => m[7].attributes[0].1 = Value::Int(100),
                _ => unreachable!(),
            }
            assert!(!actors_fit(&m, 64, 64));
        }
    }

    #[test]
    fn bounded_poses_leave_first_flight_retreat_and_downward_spike_live() {
        for p in [
            (-120, 72),
            (-43, 61),
            (-36, 63),
            (32, 63),
            (32, 80),
            (-80, 80),
        ] {
            assert_eq!(endpoint(p.0, p.1), Ok(false));
        }
        for p in [(36, 63), (-140, 72), (-120, 68), (0, -56), (0, 96)] {
            assert_eq!(endpoint(p.0, p.1), Ok(true));
        }
        for p in [(41, 63), (-153, 72), (-120, 63), (0, -69), (0, 101)] {
            assert!(endpoint(p.0, p.1).is_err());
        }
    }
}
