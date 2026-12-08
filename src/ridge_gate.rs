//! Solids that close behind a player entering a Golden Ridge junction.

use crate::{
    map::{Node, Value},
    room_collision::{coord, SolidRect},
    terrain::TerrainError,
};

const WAIT: u8 = 32;
const TRAVEL: u8 = 60;

#[derive(Clone, Copy, Debug)]
pub(crate) struct RidgeGate {
    closed: SolidRect,
    parked: SolidRect,
    entry_age: Option<u8>,
}

impl RidgeGate {
    pub(crate) fn load(
        room: &Node<'_>,
        player: Option<SolidRect>,
    ) -> Result<Vec<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid ridge gate geometry");
        room.children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|n| &n.children)
            .filter(|n| n.name == "ridgeGate")
            // The preview has no recorded berries or used keys. A gate
            // that requires either is absent until that inventory exists.
            .filter(|n| {
                !n.attributes.iter().any(|(key, value)| {
                    matches!(*key, "strawberries" | "keys")
                        && !matches!(value, Value::Text(ids) if ids.is_empty())
                })
            })
            .map(|n| {
                let w = coord(n, "width")
                    .filter(|w| (1..=16_384).contains(w))
                    .ok_or(BAD)?;
                let h = coord(n, "height")
                    .filter(|h| (1..=16_384).contains(h))
                    .ok_or(BAD)?;
                let rect = |location: &Node<'_>| {
                    let left = coord(location, "x")?;
                    let top = coord(location, "y")?;
                    [left, top]
                        .into_iter()
                        .all(|v| v.unsigned_abs() <= 1_000_000)
                        .then_some(())?;
                    Some(SolidRect {
                        left,
                        top,
                        right: left.checked_add(w)?,
                        bottom: top.checked_add(h)?,
                    })
                };
                let closed = rect(n).ok_or(BAD)?;
                let mut nodes = n.children.iter().filter(|n| n.name == "node");
                let node = nodes.next();
                let parked = node.map(rect).unwrap_or(Some(closed)).ok_or(BAD)?;
                if nodes.next().is_some()
                    || parked.left.abs_diff(closed.left) > 16_384
                    || parked.top.abs_diff(closed.top) > 16_384
                {
                    return Err(BAD);
                }
                let opens_for_entry = node.is_some()
                    && player.is_some_and(|p| closed.overlaps(p.left, p.top, p.right, p.bottom));
                Ok(Self {
                    closed,
                    parked,
                    entry_age: opens_for_entry.then_some(0),
                })
            })
            .collect()
    }

    pub(crate) fn solid(self) -> Option<SolidRect> {
        let age = match self.entry_age {
            None => return Some(self.closed),
            Some(0) => return None,
            Some(age) => age,
        };
        let left_over = f32::from(TRAVEL - age.saturating_sub(WAIT)) / f32::from(TRAVEL);
        let eased = 1.0 - left_over.powi(3);
        let shift = |from: i32, to: i32| ((to - from) as f32 * eased).round_ties_even() as i32;
        let dx = shift(self.parked.left, self.closed.left);
        let dy = shift(self.parked.top, self.closed.top);
        Some(SolidRect {
            left: self.parked.left + dx,
            top: self.parked.top + dy,
            right: self.parked.right + dx,
            bottom: self.parked.bottom + dy,
        })
    }

    pub(crate) fn step(&mut self) {
        self.entry_age = self
            .entry_age
            .and_then(|age| (age + 1 < WAIT + TRAVEL).then_some(age + 1));
    }
}
