//! Green dash bubbles in the Golden Ridge preview.

use crate::{
    locomotion::NormalLocomotion,
    map::{Node, Value},
    room_collision::coord,
    terrain::TerrainError,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Ready,
    Holding(u8),
    Launching,
    Returning(u8),
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct GreenBooster {
    pub(crate) anchor: [i32; 2],
    phase: Phase,
}

impl GreenBooster {
    pub(crate) fn load(room: &Node<'_>) -> Result<Vec<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid green dash bubble");
        let entities = room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|n| &n.children)
            .filter(|n| n.name == "booster");
        let mut boosters = Vec::new();
        for entity in entities {
            match entity.attributes.iter().find(|(k, _)| *k == "red") {
                Some((_, Value::Bool(true))) => continue,
                Some((_, Value::Bool(false))) | None => {}
                _ => return Err(BAD),
            }
            let axis = |key| {
                coord(room, key)
                    .zip(coord(entity, key))
                    .and_then(|(origin, offset)| origin.checked_add(offset))
                    .ok_or(BAD)
            };
            boosters.push(Self {
                anchor: [axis("x")?, axis("y")?],
                phase: Phase::Ready,
            });
        }
        Ok(boosters)
    }

    pub(crate) fn observe(&mut self, actor: NormalLocomotion, height: i32) -> bool {
        if self.phase != Phase::Ready {
            return false;
        }
        let x = i64::from(actor.horizontal.position());
        let y = i64::from(actor.vertical.axis.position());
        let [cx, cy] = [i64::from(self.anchor[0]), i64::from(self.anchor[1]) + 2];
        let dx = cx.abs_diff(cx.clamp(x - 4, x + 4));
        let dy = cy.abs_diff(cy.clamp(y - i64::from(height), y - 2));
        if dx >= 10 || dy >= 10 || dx * dx + dy * dy >= 100 {
            return false;
        }
        self.phase = Phase::Holding(0);
        true
    }

    pub(crate) fn step_hold(&mut self, wants_dash: bool) -> bool {
        let Phase::Holding(age) = self.phase else {
            return false;
        };
        if wants_dash || age >= 16 {
            self.phase = Phase::Launching;
            return true;
        }
        self.phase = Phase::Holding(age + 1);
        false
    }

    pub(crate) fn advance(&mut self, active_dash: bool) {
        self.phase = match self.phase {
            Phase::Launching if !active_dash => Phase::Returning(60),
            Phase::Returning(1) => Phase::Ready,
            Phase::Returning(ticks) => Phase::Returning(ticks - 1),
            other => other,
        };
    }

    pub(crate) fn marker(self) -> Option<[i64; 4]> {
        (self.phase == Phase::Ready).then(|| {
            let [x, y] = self.anchor.map(i64::from);
            [x - 8, y - 8, x + 8, y + 8]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{movement::PixelAxis, vertical::NormalVertical};

    #[test]
    fn circular_capture_and_timed_return() {
        let mut bubble = GreenBooster {
            anchor: [0, 0],
            phase: Phase::Ready,
        };
        let actor = |x, y| NormalLocomotion {
            horizontal: PixelAxis::new(x),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
        };
        assert!(!bubble.observe(actor(13, 18), 11));
        assert!(bubble.observe(actor(0, 7), 11));
        assert!(bubble.marker().is_none());
        for _ in 0..16 {
            assert!(!bubble.step_hold(false));
        }
        assert!(bubble.step_hold(false));
        bubble.advance(true);
        bubble.advance(false);
        for _ in 0..59 {
            assert!(bubble.marker().is_none());
            bubble.advance(false);
        }
        assert!(bubble.marker().is_none());
        bubble.advance(false);
        assert!(bubble.marker().is_some());
    }
}
