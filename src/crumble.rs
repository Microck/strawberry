//! Collision clock for the normal top contact of an eight-pixel crumble block.

use crate::{
    map::Node,
    room_collision::{coord, SolidRect},
    terrain::TerrainError,
};

const MIN_WARNING: u8 = 13;
const MAX_WARNING: u8 = 37;
const REBUILD_DELAY: u8 = 121;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Ready,
    Warning(u8),
    Missing(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CrumbleBlock {
    pub rect: SolidRect,
    phase: Phase,
}

impl CrumbleBlock {
    pub fn from_room(room: &Node<'_>) -> Result<Vec<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid crumble block geometry");
        room.children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|n| &n.children)
            .filter(|n| n.name == "crumbleBlock")
            .map(|n| {
                let left = coord(n, "x").ok_or(BAD)?;
                let top = coord(n, "y").ok_or(BAD)?;
                let right = coord(n, "width")
                    .filter(|w| (1..=16_384).contains(w))
                    .and_then(|w| left.checked_add(w))
                    .ok_or(BAD)?;
                let bottom = top.checked_add(8).ok_or(BAD)?;
                Ok(Self {
                    rect: SolidRect {
                        left,
                        top,
                        right,
                        bottom,
                    },
                    phase: Phase::Ready,
                })
            })
            .collect()
    }

    pub fn solid(self) -> bool {
        !matches!(self.phase, Phase::Missing(_))
    }

    pub fn warning(self) -> bool {
        matches!(self.phase, Phase::Warning(_))
    }

    /// The warning starts on top contact. Leaving early takes effect only
    /// after the minimum warning; a held contact still times out.
    pub fn step(&mut self, top_contact: bool, occupied: bool) {
        self.phase = match self.phase {
            Phase::Ready if top_contact => Phase::Warning(0),
            Phase::Warning(age)
                if age + 1 >= MAX_WARNING || (age + 1 >= MIN_WARNING && !top_contact) =>
            {
                Phase::Missing(REBUILD_DELAY)
            }
            Phase::Warning(age) => Phase::Warning(age + 1),
            Phase::Missing(1) if !occupied => Phase::Ready,
            Phase::Missing(ticks) => Phase::Missing(ticks.saturating_sub(1).max(1)),
            state => state,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::{CrumbleBlock, Phase, SolidRect, MAX_WARNING, MIN_WARNING, REBUILD_DELAY};

    fn block() -> CrumbleBlock {
        CrumbleBlock {
            rect: SolidRect {
                left: 0,
                top: 16,
                right: 24,
                bottom: 24,
            },
            phase: Phase::Ready,
        }
    }

    #[test]
    fn early_departure_cannot_skip_warning_and_reform_waits_for_clearance() {
        let mut b = block();
        b.step(false, false);
        assert!(b.solid() && !b.warning());
        b.step(true, false);
        for _ in 1..MIN_WARNING {
            b.step(false, false);
            assert!(b.solid() && b.warning());
        }
        b.step(false, false);
        assert!(!b.solid());
        for _ in 0..REBUILD_DELAY + 5 {
            b.step(false, true);
            assert!(!b.solid());
        }
        b.step(false, false);
        assert!(b.solid() && !b.warning());
    }

    #[test]
    fn standing_blocks_expire_and_use_the_full_rebuild_delay() {
        let mut b = block();
        b.step(true, false);
        for _ in 1..MAX_WARNING {
            b.step(true, false);
            assert!(b.solid());
        }
        b.step(true, false);
        for _ in 1..REBUILD_DELAY {
            b.step(false, false);
            assert!(!b.solid());
        }
        b.step(false, false);
        assert!(b.solid());
    }
}
