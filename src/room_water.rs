//! Authored water geometry. These regions do not participate in collision or movement.

use crate::{
    map::{Node, Value},
    terrain::TerrainError,
};

const BAD: TerrainError = TerrainError("invalid water geometry");

/// A nonempty rectangle in map coordinates, with exclusive right and bottom edges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaterRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl WaterRect {
    /// Return the left, top, right, and bottom edges, in that order.
    pub fn bounds(self) -> [i32; 4] {
        [self.left, self.top, self.right, self.bottom]
    }

    /// Test a half-open rectangle. Empty or reversed queries never overlap.
    pub fn overlaps(self, left: i32, top: i32, right: i32, bottom: i32) -> bool {
        left < right
            && top < bottom
            && left < self.right
            && self.left < right
            && top < self.bottom
            && self.top < bottom
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct RoomWater(Vec<WaterRect>);

/// Results of the two ordered standing-hull geometry queries.
/// These results do not authorize any gameplay state transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StandingWaterProbe {
    /// The upward-shifted hull missed, so the standing hull was not sampled.
    ShiftedMiss,
    /// Only the upward-shifted hull intersected; no state is inferred.
    ShiftedOnly,
    /// Both hulls intersected, with the shifted hull sampled first.
    BothOverlap,
}

fn standing_probe(
    center_x: i32,
    feet_y: i32,
    mut overlaps: impl FnMut([i32; 4]) -> bool,
) -> Result<StandingWaterProbe, TerrainError> {
    let left = center_x.checked_sub(4).ok_or(BAD)?;
    let right = center_x.checked_add(4).ok_or(BAD)?;
    let top = feet_y.checked_sub(11).ok_or(BAD)?;
    let shifted_top = top.checked_sub(8).ok_or(BAD)?;
    let shifted_bottom = feet_y.checked_sub(8).ok_or(BAD)?;

    if !overlaps([left, shifted_top, right, shifted_bottom]) {
        Ok(StandingWaterProbe::ShiftedMiss)
    } else if overlaps([left, top, right, feet_y]) {
        Ok(StandingWaterProbe::BothOverlap)
    } else {
        Ok(StandingWaterProbe::ShiftedOnly)
    }
}

fn integer(node: &Node<'_>, name: &str) -> Option<i32> {
    let mut values = node.attributes.iter().filter(|(key, _)| *key == name);
    let value = &values.next()?.1;
    if values.next().is_some() {
        return None;
    }
    match value {
        Value::Byte(n) => Some(i32::from(*n)),
        Value::Short(n) => Some(i32::from(*n)),
        Value::Int(n) => Some(*n),
        _ => None,
    }
}

impl RoomWater {
    /// Read direct water entities with checked map offsets. Other entities
    /// are ignored; a level with no water has no geometry to translate.
    pub fn from_room(room: &Node<'_>) -> Result<Self, TerrainError> {
        if room.name != "level" {
            return Err(TerrainError("expected a level node"));
        }

        let mut waters = room
            .children
            .iter()
            .filter(|layer| layer.name == "entities")
            .flat_map(|layer| &layer.children)
            .filter(|entity| entity.name == "water")
            .peekable();
        if waters.peek().is_none() {
            return Ok(Self(Vec::new()));
        }

        let x = integer(room, "x").ok_or(BAD)?;
        let y = integer(room, "y").ok_or(BAD)?;
        waters
            .map(|entity| {
                let left = x.checked_add(integer(entity, "x").ok_or(BAD)?).ok_or(BAD)?;
                let top = y.checked_add(integer(entity, "y").ok_or(BAD)?).ok_or(BAD)?;
                let width = integer(entity, "width").filter(|&n| n > 0).ok_or(BAD)?;
                let height = integer(entity, "height").filter(|&n| n > 0).ok_or(BAD)?;
                Ok(WaterRect {
                    left,
                    top,
                    right: left.checked_add(width).ok_or(BAD)?,
                    bottom: top.checked_add(height).ok_or(BAD)?,
                })
            })
            .collect::<Result<Vec<_>, TerrainError>>()
            .map(Self)
    }

    /// Compare the shifted and unshifted 8×11 standing hulls in world coordinates.
    ///
    /// The first query uses the hull eight pixels upward. The unshifted query
    /// runs only after a hit. Unrepresentable coordinates return an error
    /// without sampling either hull. This does not inspect player posture,
    /// movement, water state, or velocity; callers must qualify the standing hull.
    pub fn probe_standing(
        &self,
        center_x: i32,
        feet_y: i32,
    ) -> Result<StandingWaterProbe, TerrainError> {
        standing_probe(center_x, feet_y, |[left, top, right, bottom]| {
            self.overlaps(left, top, right, bottom)
        })
    }

    pub fn regions(&self) -> &[WaterRect] {
        &self.0
    }

    /// Geometric intersection only, not a swimming-state or solidity test.
    pub fn overlaps(&self, left: i32, top: i32, right: i32, bottom: i32) -> bool {
        self.0
            .iter()
            .any(|region| region.overlaps(left, top, right, bottom))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn water(x: i32, y: i32, width: i32, height: i32) -> Node<'static> {
        Node {
            name: "water",
            attributes: vec![
                ("x", Value::Int(x)),
                ("y", Value::Int(y)),
                ("width", Value::Int(width)),
                ("height", Value::Int(height)),
            ],
            children: Vec::new(),
        }
    }

    fn level(children: Vec<Node<'static>>) -> Node<'static> {
        Node {
            name: "level",
            attributes: vec![("x", Value::Short(-30)), ("y", Value::Byte(90))],
            children: vec![Node {
                name: "entities",
                attributes: Vec::new(),
                children,
            }],
        }
    }

    #[test]
    fn offsets_and_dimensions_use_exact_map_integers() {
        let mut first = water(12, -9, 15, 21);
        first.attributes[2].1 = Value::Byte(15);
        first.attributes[3].1 = Value::Short(21);
        let room = level(vec![first, water(59, 38, 6, 8)]);
        let result = RoomWater::from_room(&room).unwrap();
        let bounds: Vec<_> = result.regions().iter().map(|r| r.bounds()).collect();
        assert_eq!(bounds, [[-18, 81, -3, 102], [29, 128, 35, 136]]);
    }

    #[test]
    fn overlap_is_half_open_on_every_edge() {
        let result = RoomWater::from_room(&level(vec![water(30, -90, 8, 8)])).unwrap();
        assert!(result.overlaps(0, 0, 8, 8));
        assert!(result.overlaps(-2, -2, 1, 1));
        assert!(result.overlaps(7, 7, 9, 9));
        for [l, t, r, b] in [
            [-3, 1, 0, 2],
            [8, 1, 9, 2],
            [2, -3, 3, 0],
            [2, 8, 3, 10],
            [4, 1, 4, 2],
            [1, 4, 2, 4],
            [6, 1, 5, 2],
            [1, 6, 2, 5],
        ] {
            assert!(!result.overlaps(l, t, r, b));
        }
    }

    #[test]
    fn ignore_missing_layers_and_non_water_entities() {
        let room = Node {
            name: "level",
            attributes: Vec::new(),
            children: Vec::new(),
        };
        let empty = RoomWater::from_room(&room).unwrap();
        assert!(empty.regions().is_empty());
        assert!(!empty.overlaps(i32::MIN, i32::MIN, i32::MAX, i32::MAX));

        let mut other = water(0, 0, 0, 0);
        other.name = "not_water";
        other.children.push(water(0, 0, 8, 8));
        let room = level(vec![other]);
        assert!(RoomWater::from_room(&room).unwrap().regions().is_empty());

        let mut misplaced = level(Vec::new());
        misplaced.children.push(water(0, 0, 8, 8));
        assert!(RoomWater::from_room(&misplaced)
            .unwrap()
            .regions()
            .is_empty());
    }

    #[test]
    fn reject_missing_ambiguous_or_inexact_geometry() {
        let mut missing = water(0, 0, 4, 4);
        missing.attributes.pop();
        let mut duplicate = water(0, 0, 4, 4);
        duplicate.attributes.push(("x", Value::Int(1)));
        let mut float = water(0, 0, 4, 4);
        float.attributes[2].1 = Value::Float(4.0);
        let mut bad_room = level(vec![water(0, 0, 4, 4)]);
        bad_room.attributes[0].1 = Value::Bool(false);
        assert!(RoomWater::from_room(&bad_room).is_err());
        bad_room.name = "entities";
        assert!(RoomWater::from_room(&bad_room).is_err());

        for invalid in [
            missing,
            duplicate,
            float,
            water(0, 0, 4, 0),
            water(0, 0, -1, 4),
        ] {
            let room = level(vec![water(0, 0, 4, 4), invalid]);
            assert_eq!(RoomWater::from_room(&room), Err(BAD));
        }
    }

    #[test]
    fn reject_map_offset_and_extent_overflow() {
        for invalid in [
            water(i32::MIN, 0, 4, 4),
            water(0, i32::MAX, 4, 4),
            water(i32::MAX, 0, 31, 4),
            water(0, i32::MAX - 90, 4, 1),
        ] {
            assert_eq!(RoomWater::from_room(&level(vec![invalid])), Err(BAD));
        }
        let edge = level(vec![water(i32::MAX, -90, 30, 1)]);
        assert_eq!(
            RoomWater::from_room(&edge).unwrap().regions()[0].bounds(),
            [i32::MAX - 30, 0, i32::MAX, 1],
        );
    }

    #[test]
    fn miss_does_not_evaluate_the_second_hull() {
        let water = RoomWater::from_room(&level(vec![water(30, -85, 8, 3)])).unwrap();
        // Feet y=8: the shifted bottom only touches; the unshifted overlaps.
        assert!(water.overlaps(-4, -3, 4, 8));
        assert_eq!(
            water.probe_standing(0, 8),
            Ok(StandingWaterProbe::ShiftedMiss)
        );
        let mut queries = Vec::new();
        assert_eq!(
            standing_probe(0, 8, |q| {
                queries.push(q);
                false
            }),
            Ok(StandingWaterProbe::ShiftedMiss)
        );
        assert_eq!(queries, [[-4, -11, 4, 0]]);
    }

    #[test]
    fn uses_exact_query_order_after_shifted_hit() {
        for (second, expected) in [
            (false, StandingWaterProbe::ShiftedOnly),
            (true, StandingWaterProbe::BothOverlap),
        ] {
            let mut queries = Vec::new();
            assert_eq!(
                standing_probe(-6, -7, |q| {
                    queries.push(q);
                    queries.len() == 1 || second
                }),
                Ok(expected)
            );
            assert_eq!(queries, [[-10, -26, -2, -15], [-10, -18, -2, -7]]);
        }
    }

    #[test]
    fn distinguishes_shifted_only_from_both_overlapping() {
        let shifted = RoomWater::from_room(&level(vec![water(30, -100, 8, 3)])).unwrap();
        let both = RoomWater::from_room(&level(vec![water(30, -94, 8, 3)])).unwrap();
        assert_eq!(
            shifted.probe_standing(0, 8),
            Ok(StandingWaterProbe::ShiftedOnly)
        );
        assert_eq!(
            both.probe_standing(0, 8),
            Ok(StandingWaterProbe::BothOverlap)
        );
    }

    #[test]
    fn touching_horizontal_edge_is_not_a_hit() {
        let water = RoomWater::from_room(&level(vec![water(34, -95, 4, 5)])).unwrap();
        assert_eq!(
            water.probe_standing(0, 8),
            Ok(StandingWaterProbe::ShiftedMiss)
        );
        assert_eq!(
            water.probe_standing(1, 8),
            Ok(StandingWaterProbe::BothOverlap)
        );
    }

    #[test]
    fn coordinate_failures_do_not_query_geometry() {
        for (x, y) in [
            (i32::MIN + 3, 0),
            (i32::MAX - 3, 0),
            (0, i32::MIN + 10),
            (0, i32::MIN + 18),
        ] {
            assert_eq!(
                standing_probe(x, y, |_| panic!("invalid geometry sampled")),
                Err(BAD)
            );
        }
        let empty = RoomWater(Vec::new());
        assert_eq!(
            empty.probe_standing(i32::MAX - 4, i32::MIN + 19),
            Ok(StandingWaterProbe::ShiftedMiss)
        );
    }
}
