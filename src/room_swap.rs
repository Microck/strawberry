//! Collision integration for dash-triggered moving solids.

use super::{carry_solid_rider, RoomRun, REFERENCE_DT};
use crate::{locomotion::CollisionProbe, room_collision::SolidRect, terrain::TerrainError};

impl RoomRun {
    /// Current Mirror Temple swap blocks in world space, with the dash hold flag.
    pub fn swap_block_rectangles(&self) -> impl Iterator<Item = ([i64; 4], bool)> + '_ {
        let [x, y] = [i64::from(self.bounds.left), i64::from(self.bounds.top)];
        self.swap_blocks.iter().map(move |block| {
            let body = block.solid();
            (
                [
                    x + i64::from(body.left),
                    y + i64::from(body.top),
                    x + i64::from(body.right),
                    y + i64::from(body.bottom),
                ],
                block.extending(),
            )
        })
    }

    pub(super) fn advance_swap_blocks(&mut self) -> Result<bool, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid swap block motion");
        let crouched = self.grip.crouched;
        let height = self.collider_height();
        let origin = [self.bounds.left, self.bounds.top];
        let mut crushed = false;
        for (i, block) in self.swap_blocks.iter_mut().enumerate() {
            let from = block.solid();
            let before = block.world_position(origin).ok_or(BAD)?;
            block.step(origin, REFERENCE_DT).ok_or(BAD)?;
            let to = block.solid();
            if from == to {
                continue;
            }
            let mut x = self
                .actor
                .horizontal
                .position()
                .checked_sub(origin[0])
                .ok_or(BAD)?;
            let mut y = self
                .actor
                .vertical
                .axis
                .position()
                .checked_sub(origin[1])
                .ok_or(BAD)?;
            let rider = self.actor.vertical.speed >= 0.0 && from.supports(x, y)
                || self.grip.current.is_some()
                    && (x.checked_add(4) == Some(from.left)
                        || x.checked_sub(4) == Some(from.right))
                    && y > from.top
                    && y.checked_sub(height).ok_or(BAD)? < from.bottom;
            self.collision.swap_solids[i] = None;
            let across = SolidRect {
                left: to.left,
                right: to.right,
                ..from
            };
            for (prev, next) in [(from, across), (across, to)] {
                let dx = next.left - prev.left;
                let dy = next.top - prev.top;
                if dx == 0 && dy == 0 {
                    continue;
                }
                let [left, top, right] = [
                    x.checked_sub(4).ok_or(BAD)?,
                    y.checked_sub(height).ok_or(BAD)?,
                    x.checked_add(4).ok_or(BAD)?,
                ];
                let push = if rider {
                    [dx, dy]
                } else if !next.overlaps(left, top, right, y) {
                    [0, 0]
                } else if dx < 0 {
                    [next.left - right, 0]
                } else if dx > 0 {
                    [next.right - left, 0]
                } else if dy < 0 {
                    [0, next.top - y]
                } else {
                    [0, next.bottom - top]
                };
                x = carry_solid_rider(&mut self.actor.horizontal, x, push[0], |x| {
                    self.collision
                        .blocks_posture(CollisionProbe::Horizontal, x, y, crouched)
                })
                .ok_or(BAD)?;
                y = carry_solid_rider(&mut self.actor.vertical.axis, y, push[1], |y| {
                    self.collision.blocks_posture(
                        if push[1] < 0 {
                            CollisionProbe::Up
                        } else {
                            CollisionProbe::Down
                        },
                        x,
                        y,
                        crouched,
                    )
                })
                .ok_or(BAD)?;
                crushed |= next.overlaps(
                    x.checked_sub(4).ok_or(BAD)?,
                    y.checked_sub(height).ok_or(BAD)?,
                    x.checked_add(4).ok_or(BAD)?,
                    y,
                );
            }
            if rider {
                self.zip_lift.renew(
                    before,
                    block.world_position(origin).ok_or(BAD)?,
                    from.top != to.top,
                );
            }
            self.collision.swap_solids[i] = Some(to);
        }
        Ok(crushed)
    }
}
