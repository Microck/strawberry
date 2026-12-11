//! Authored ordinary strawberry markers, not collectible actors.

use std::collections::BTreeSet;

use crate::{
    map::{Node, Value},
    terrain::TerrainError,
};

const BAD: TerrainError = TerrainError("invalid ordinary strawberry marker geometry");

/// A map marker, with no collision, follower, or collection state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StrawberryMarker {
    room_local_id: i32,
    world_position: [i32; 2],
}

impl StrawberryMarker {
    /// This ID is scoped to the source map and room; it is not globally unique.
    pub fn room_local_id(self) -> i32 {
        self.room_local_id
    }

    /// The authored point in map/world coordinates, not a hitbox.
    pub fn world_position(self) -> [i32; 2] {
        self.world_position
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct RoomStrawberryMarkers(Vec<StrawberryMarker>);

fn attribute<'n, 'a>(
    node: &'n Node<'a>,
    name: &str,
) -> Result<Option<&'n Value<'a>>, TerrainError> {
    let mut values = node.attributes.iter().filter(|(key, _)| *key == name);
    let value = values.next().map(|(_, value)| value);
    if values.next().is_some() {
        return Err(BAD);
    }
    Ok(value)
}

fn integer(node: &Node<'_>, name: &str) -> Result<i32, TerrainError> {
    match attribute(node, name)? {
        Some(Value::Byte(n)) => Ok(i32::from(*n)),
        Some(Value::Short(n)) => Ok(i32::from(*n)),
        Some(Value::Int(n)) => Ok(*n),
        _ => Err(BAD),
    }
}

fn flag(node: &Node<'_>, name: &str) -> Result<bool, TerrainError> {
    match attribute(node, name)? {
        None => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(BAD),
    }
}

fn ordinary(node: &Node<'_>) -> Result<bool, TerrainError> {
    let winged = flag(node, "winged")?;
    let moon = flag(node, "moon")?;
    if node.children.iter().any(|child| child.name != "node") {
        return Err(BAD);
    }
    Ok(!winged && !moon && node.children.is_empty())
}

impl RoomStrawberryMarkers {
    /// Read direct, ordinary `strawberry` entities in authored order. Excludes
    /// gold, winged, moon, and path-node variants. Rejects ambiguous or
    /// unrepresentable markers rather than returning a partial ordinary list.
    /// This method neither creates actors nor changes the room or save.
    pub fn from_room(room: &Node<'_>) -> Result<Self, TerrainError> {
        if room.name != "level" {
            return Err(TerrainError("expected a level node"));
        }

        let mut origin = None;
        let mut ids = BTreeSet::new();
        let mut markers = Vec::new();
        for entity in room
            .children
            .iter()
            .filter(|layer| layer.name == "entities")
            .flat_map(|layer| &layer.children)
            .filter(|entity| entity.name == "strawberry")
        {
            if !ordinary(entity)? {
                continue;
            }

            let [room_x, room_y] = if let Some(origin) = origin {
                origin
            } else {
                let position = [integer(room, "x")?, integer(room, "y")?];
                origin = Some(position);
                position
            };
            let room_local_id = integer(entity, "id")?;
            if !ids.insert(room_local_id) {
                return Err(BAD);
            }
            markers.push(StrawberryMarker {
                room_local_id,
                world_position: [
                    room_x.checked_add(integer(entity, "x")?).ok_or(BAD)?,
                    room_y.checked_add(integer(entity, "y")?).ok_or(BAD)?,
                ],
            });
        }
        Ok(Self(markers))
    }

    pub fn markers(&self) -> &[StrawberryMarker] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn berry(id: i32) -> Node<'static> {
        node(
            "strawberry",
            vec![
                ("id", Value::Int(id)),
                ("x", Value::Byte(6)),
                ("y", Value::Short(-23)),
            ],
            vec![],
        )
    }

    fn level(children: Vec<Node<'static>>) -> Node<'static> {
        node(
            "level",
            vec![("x", Value::Short(-90)), ("y", Value::Int(-40))],
            vec![node("entities", vec![], children)],
        )
    }

    #[test]
    fn reads_room_local_ids_and_world_points_in_authored_order() {
        let mut first = berry(17);
        first.attributes[0].1 = Value::Byte(17);
        first.attributes.push(("winged", Value::Bool(false)));
        let mut second = berry(4);
        second.attributes[0].1 = Value::Short(4);
        second.attributes.push(("moon", Value::Bool(false)));
        let mut room = level(vec![first]);
        room.children.push(node("entities", vec![], vec![second]));
        let result = RoomStrawberryMarkers::from_room(&room).unwrap();
        let points: Vec<_> = result
            .markers()
            .iter()
            .map(|&marker| (marker.room_local_id(), marker.world_position()))
            .collect();
        assert_eq!(points, [(17, [-84, -63]), (4, [-84, -63])]);

        let other_room = RoomStrawberryMarkers::from_room(&level(vec![berry(17)])).unwrap();
        assert_eq!(other_room.markers()[0].room_local_id(), 17);
    }

    #[test]
    fn ignores_absent_layers_and_non_direct_or_special_variants() {
        let empty = node("level", vec![], vec![]);
        assert!(RoomStrawberryMarkers::from_room(&empty)
            .unwrap()
            .markers()
            .is_empty());

        let mut winged = berry(1);
        winged.attributes.push(("winged", Value::Bool(true)));
        let mut moon = berry(2);
        moon.attributes.push(("moon", Value::Bool(true)));
        let mut path = berry(3);
        path.children.push(node("node", vec![], vec![]));
        let golden = node("goldenBerry", vec![], vec![]);
        let nested = node("unrelated", vec![], vec![berry(4)]);
        let room = node(
            "level",
            vec![],
            vec![
                node("entities", vec![], vec![winged, moon, path, golden, nested]),
                node("triggers", vec![], vec![berry(5)]),
                berry(6),
            ],
        );
        assert!(RoomStrawberryMarkers::from_room(&room)
            .unwrap()
            .markers()
            .is_empty());
    }

    #[test]
    fn rejects_wrong_room_and_missing_or_ambiguous_marker_fields() {
        assert!(RoomStrawberryMarkers::from_room(&node("not-a-room", vec![], vec![])).is_err());

        for index in 0..3 {
            let mut missing = berry(1);
            missing.attributes.remove(index);
            assert!(RoomStrawberryMarkers::from_room(&level(vec![missing])).is_err());
            let mut repeated = berry(1);
            let name = repeated.attributes[index].0;
            repeated.attributes.push((name, Value::Int(12)));
            assert!(RoomStrawberryMarkers::from_room(&level(vec![repeated])).is_err());
        }

        assert!(RoomStrawberryMarkers::from_room(&level(vec![berry(1), berry(1)])).is_err());
        let mut across_layers = level(vec![berry(1)]);
        across_layers
            .children
            .push(node("entities", vec![], vec![berry(1)]));
        assert!(RoomStrawberryMarkers::from_room(&across_layers).is_err());

        let mut room_missing_x = level(vec![berry(1)]);
        room_missing_x.attributes.remove(0);
        assert!(RoomStrawberryMarkers::from_room(&room_missing_x).is_err());
        let mut room_dupe_y = level(vec![berry(1)]);
        room_dupe_y.attributes.push(("y", Value::Int(2)));
        assert!(RoomStrawberryMarkers::from_room(&room_dupe_y).is_err());
    }

    #[test]
    fn rejects_float_geometry_overflow_and_unknown_variant_metadata() {
        let mut float = berry(1);
        float.attributes[1].1 = Value::Float(6.0);
        assert!(RoomStrawberryMarkers::from_room(&level(vec![float])).is_err());

        let mut right_overflow = level(vec![berry(1)]);
        right_overflow.attributes[0].1 = Value::Int(i32::MAX);
        assert!(RoomStrawberryMarkers::from_room(&right_overflow).is_err());
        let mut top_overflow = level(vec![berry(1)]);
        top_overflow.attributes[1].1 = Value::Int(i32::MIN);
        assert!(RoomStrawberryMarkers::from_room(&top_overflow).is_err());

        let mut bad_flag = berry(1);
        bad_flag.attributes.push(("moon", Value::Byte(1)));
        assert!(RoomStrawberryMarkers::from_room(&level(vec![bad_flag])).is_err());
        let mut repeated_flag = berry(1);
        repeated_flag.attributes.push(("winged", Value::Bool(true)));
        repeated_flag
            .attributes
            .push(("winged", Value::Bool(false)));
        assert!(RoomStrawberryMarkers::from_room(&level(vec![repeated_flag])).is_err());
        let mut unknown_child = berry(1);
        unknown_child.children.push(node("other", vec![], vec![]));
        assert!(RoomStrawberryMarkers::from_room(&level(vec![unknown_child])).is_err());
    }
}
