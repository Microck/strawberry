//! Explicit Core B closed-door geometry only. No session or entitlement.
use crate::{
    core_heart_gate::CoreGateSlabs,
    map::{Map, Value},
};
pub const ERROR: &str = "--core-b-onward requires the supported authored Core B map";

/// Exact local compatibility fingerprint, not a cryptographic trust boundary.
/// The decoded physical shape is independently checked.
pub fn supported(bytes: &[u8]) -> bool {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |key, b| {
        (key ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    }) == 0xfa36_95d3_7893_9cc3
}

pub(crate) fn geometry(map: &Map<'_>) -> Option<CoreGateSlabs> {
    if map.name != "9H-Core" {
        return None;
    }
    fn only<T>(mut values: impl Iterator<Item = T>) -> Option<T> {
        let value = values.next()?;
        values.next().is_none().then_some(value)
    }
    let levels = only(map.root.children.iter().filter(|n| n.name == "levels"))?;
    let room = only(levels.children.iter().filter(|n| {
        n.name == "level"
            && n.attributes
                .iter()
                .any(|(k, v)| *k == "name" && matches!(v,Value::Text(s) if s=="lvl_01"))
    }))?;
    closed_shape(room)
}

pub fn qualified(map: &Map<'_>) -> bool {
    geometry(map).is_some()
}

fn closed_shape(room: &crate::map::Node<'_>) -> Option<crate::core_heart_gate::CoreGateSlabs> {
    use crate::{core_heart_gate::CoreGateSlabs, map::Value, room_collision::coord};
    let text = |k, v| {
        let mut a = room.attributes.iter().filter(|(key, _)| *key == k);
        matches!(a.next(),Some((_,Value::Text(s))) if s==v) && a.next().is_none()
    };
    let int = |p: &crate::map::Node<'_>, k| {
        (p.attributes.iter().filter(|(key, _)| *key == k).count() == 1)
            .then(|| coord(p, k))
            .flatten()
    };
    if room.name != "level" || !text("name", "lvl_01") {
        return None;
    }
    let mut groups = room.children.iter().filter(|n| n.name == "entities");
    let entities = groups.next()?;
    if groups.next().is_some() {
        return None;
    }
    let mut gates = entities
        .children
        .iter()
        .filter(|e| e.name == "heartGemDoor");
    let g = gates.next()?;
    let [node] = g.children.as_slice() else {
        return None;
    };
    if gates.next().is_some() || node.name != "node" || !node.children.is_empty() {
        return None;
    }
    let mut hide = g.attributes.iter().filter(|(k, _)| *k == "startHidden");
    if !matches!(
        hide.next(),
        Some((_, Value::Bool(false))) | Some((_, Value::Byte(0)))
    ) || hide.next().is_some()
    {
        return None;
    }
    let (rx, ry, rw, rh) = (
        int(room, "x")?,
        int(room, "y")?,
        int(room, "width")?,
        int(room, "height")?,
    );
    let (x, y, w, display) = (
        int(g, "x")?,
        int(g, "y")?,
        int(g, "width")?,
        int(g, "height")?,
    );
    let (nx, ny) = (int(node, "x")?, int(node, "y")?);
    if x <= 0
        || y <= 0
        || w <= 0
        || rh <= 0
        || display <= 0
        || int(g, "requires")? <= 0
        || nx != x
        || ny <= y
        || ny >= rh
        || x.checked_add(w)? >= rw
        || y.checked_add(display)? > rh
    {
        return None;
    }
    let left = rx.checked_add(x)?;
    let right = left.checked_add(w)?;
    let split = ry.checked_add(y)?;
    let top = ry.checked_sub(32)?;
    let bottom = ry.checked_add(rh)?.checked_add(32)?;
    Some(CoreGateSlabs {
        upper: [left, top, right, split],
        lower: [left, split, right, bottom],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        locomotion::CollisionProbe,
        map::{Node, Value},
    };
    fn n(
        name: &'static str,
        attrs: Vec<(&'static str, Value<'static>)>,
        kids: Vec<Node<'static>>,
    ) -> Node<'static> {
        Node {
            name,
            attributes: attrs,
            children: kids,
        }
    }
    fn fixture() -> Node<'static> {
        let node = n(
            "node",
            vec![("x", Value::Int(28)), ("y", Value::Int(42))],
            vec![],
        );
        let mut attrs = [
            ("x", 28),
            ("y", 36),
            ("width", 20),
            ("height", 44),
            ("requires", 3),
        ]
        .into_iter()
        .map(|(k, v)| (k, Value::Int(v)))
        .collect::<Vec<_>>();
        attrs.push(("startHidden", Value::Bool(false)));
        let gate = n("heartGemDoor", attrs, vec![node]);
        n(
            "level",
            vec![
                ("name", Value::Text("lvl_01".into())),
                ("x", Value::Int(-52)),
                ("y", Value::Int(78)),
                ("width", Value::Int(112)),
                ("height", Value::Int(96)),
            ],
            vec![n("entities", vec![], vec![gate])],
        )
    }
    #[test]
    fn exact_full_closed_geometry_uses_room_padding_and_split() {
        let room = fixture();
        let slabs = closed_shape(&room).unwrap();
        assert_eq!(slabs.upper, [-24, 46, -4, 114]);
        assert_eq!(slabs.lower, [-24, 114, -4, 206]);
        let mut collision = crate::room_collision::RoomCollision::from_room(&room).unwrap();
        collision.bind_core_closed_slabs(slabs, [-52, 78]).unwrap();
        for y in [12, 36, 64] {
            assert!(!collision.blocks_standing(CollisionProbe::Horizontal, 24, y));
            assert!(collision.blocks_standing(CollisionProbe::Horizontal, 25, y));
        }
    }
    #[test]
    fn refuses_ambiguous_malformed_hidden_overflow_or_unknown_authored_cases() {
        for variant in 0..10 {
            let mut r = fixture();
            let g = &mut r.children[0].children[0];
            match variant {
                0 => g.children.clear(),
                1 => g.attributes.push(("x", Value::Int(22))),
                2 => g.attributes.last_mut().unwrap().1 = Value::Bool(true),
                3 => g.attributes[2].1 = Value::Int(0),
                4 => g.children[0].attributes[1].1 = Value::Int(12),
                5 => g.attributes[4].1 = Value::Text("wrong".into()),
                6 => {
                    r.children[0]
                        .children
                        .push(fixture().children.remove(0).children.remove(0));
                }
                7 => r.attributes[0].1 = Value::Text("lvl_other".into()),
                8 => r.attributes[2].1 = Value::Int(i32::MIN),
                9 => r.attributes[1].1 = Value::Int(i32::MAX),
                _ => unreachable!(),
            }
            assert!(closed_shape(&r).is_none(), "fault {variant}");
        }
    }
}
