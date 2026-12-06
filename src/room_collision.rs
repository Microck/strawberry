//! Room-local authored solids and stationary one-way platforms.

use crate::{
    locomotion::CollisionProbe,
    map::{Node, Value},
    terrain::{RoomTerrain, TerrainError},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Platform {
    left: i32,
    right: i32,
    top: i32,
}

#[derive(Debug, PartialEq, Eq)]
pub struct RoomCollision {
    pub terrain: RoomTerrain,
    platforms: Vec<Platform>,
}

pub(crate) fn coord(node: &Node<'_>, name: &str) -> Option<i32> {
    match &node.attributes.iter().find(|(k, _)| *k == name)?.1 {
        Value::Byte(n) => Some((*n).into()),
        Value::Short(n) => Some((*n).into()),
        Value::Int(n) => Some(*n),
        _ => None,
    }
}

/// Reconstruct only the bridge's intact one-way spans. Artwork variants
/// have identical spans; the two wider posts repeat on a fixed cadence.
fn append_intact_bridge(
    entity: &Node<'_>,
    platforms: &mut Vec<Platform>,
) -> Result<(), TerrainError> {
    const BAD: TerrainError = TerrainError("invalid intact bridge geometry");
    let mut left = coord(entity, "x").ok_or(BAD)?;
    let top = coord(entity, "y").ok_or(BAD)?;
    let width = coord(entity, "width")
        .filter(|w| (1..=16_384).contains(w))
        .ok_or(BAD)?;
    let end = left.checked_add(width).ok_or(BAD)?;
    let mut nodes = entity.children.iter().filter(|n| n.name == "node");
    let gap_start = nodes.next().and_then(|n| coord(n, "x")).ok_or(BAD)?;
    let gap_end = nodes.next().and_then(|n| coord(n, "x")).ok_or(BAD)?;
    if nodes.next().is_some() || gap_end < gap_start {
        return Err(BAD);
    }

    let mut plank = 0;
    while left < end {
        let span = if matches!(plank % 11, 0 | 9) { 16 } else { 8 };
        let right = left.checked_add(span).ok_or(BAD)?;
        if left < gap_start || left >= gap_end {
            if platforms.len() >= 16_384 {
                return Err(TerrainError("too many one-way spans"));
            }
            platforms.push(Platform { left, right, top });
        }
        left = right;
        plank += 1;
    }
    Ok(())
}

impl RoomCollision {
    /// Read authored solids and intact one-way platforms. Bridge collapse is not simulated.
    /// Other entities and neighboring rooms are intentionally not loaded.
    pub fn from_room(room: &Node<'_>) -> Result<Self, TerrainError> {
        let terrain = RoomTerrain::from_room(room)?;
        let mut platforms = Vec::new();
        for entity in room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|n| n.children.iter())
        {
            if entity.name == "bridge" {
                append_intact_bridge(entity, &mut platforms)?;
                continue;
            }
            if entity.name != "jumpThru" {
                continue;
            }
            let left = coord(entity, "x").ok_or(TerrainError("invalid one-way X"))?;
            let top = coord(entity, "y").ok_or(TerrainError("invalid one-way Y"))?;
            let right = coord(entity, "width")
                .filter(|&w| w > 0)
                .and_then(|w| left.checked_add(w))
                .ok_or(TerrainError("invalid one-way width"))?;
            platforms.push(Platform { left, right, top });
        }
        Ok(Self { terrain, platforms })
    }

    pub fn one_way_spans(&self) -> impl Iterator<Item = (i32, i32, i32)> + '_ {
        self.platforms.iter().map(|p| (p.left, p.right, p.top))
    }

    pub fn one_way_count(&self) -> usize {
        self.platforms.len()
    }

    /// Test the candidate position of the normal standing collider.
    /// Coordinates are room-local. For Ground/Down, the previous Y must be
    /// exactly one pixel above the candidate. A one-way platform stops the
    /// move only when the feet cross its top and overlap its span.
    pub fn blocks_standing(&self, probe: CollisionProbe, x: i32, y: i32) -> bool {
        self.blocks_posture(probe, x, y, false)
    }

    pub(crate) fn blocks_posture(
        &self,
        probe: CollisionProbe,
        x: i32,
        y: i32,
        crouched: bool,
    ) -> bool {
        let height = if crouched { 6 } else { 11 };
        let (Some(left), Some(top), Some(right)) =
            (x.checked_sub(4), y.checked_sub(height), x.checked_add(4))
        else {
            // Out-of-range positions are outside the supported coordinate space.
            return probe != CollisionProbe::OverlappingOneWay;
        };
        if probe == CollisionProbe::OverlappingOneWay {
            return self.platforms.iter().any(|p| {
                left < p.right
                    && p.left < right
                    && i64::from(top) < i64::from(p.top) + 5
                    && p.top < y
            });
        }
        self.terrain.overlaps(left, top, right, y)
            || (matches!(probe, CollisionProbe::Ground | CollisionProbe::Down)
                && self
                    .platforms
                    .iter()
                    .any(|p| p.top.checked_add(1) == Some(y) && left < p.right && p.left < right))
    }
}
