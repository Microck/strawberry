//! Swap-mounted crystal hazards, separate from the Resort dust entities.

use super::{coord, Node, RoomRun, SolidRect, SwapBlock, TerrainError, Value};

#[derive(Debug)]
pub(super) struct MountedCrystal {
    swap: usize,
    offset: [i32; 2],
}

impl MountedCrystal {
    pub(super) fn load(room: &Node<'_>, swaps: &[SwapBlock]) -> Result<Vec<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid Temple crystal mount");
        let mut crystals = Vec::new();
        for entity in room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|group| &group.children)
            .filter(|n| {
                n.name == "spinner"
                    && n.attributes.iter().any(|(key, value)| {
                        *key == "attachToSolid" && matches!(value, Value::Bool(true))
                    })
            })
        {
            let [x, y] = [
                coord(entity, "x").ok_or(BAD)?,
                coord(entity, "y").ok_or(BAD)?,
            ];
            let mut candidates = swaps
                .iter()
                .map(SwapBlock::solid)
                .enumerate()
                .filter(|(_, r)| x >= r.left && x < r.right && y >= r.top && y < r.bottom);
            // The currently supported lower mounts sit on or inside one
            // unique swap block at rest. Other mount types stay out of scope.
            if let Some((swap, r)) = candidates.next() {
                if candidates.next().is_some() || crystals.len() >= 1024 {
                    return Err(BAD);
                }
                crystals.push(Self {
                    swap,
                    offset: [x - r.left, y - r.top],
                });
            }
        }
        Ok(crystals)
    }

    fn center(&self, swaps: &[SwapBlock]) -> [i32; 2] {
        let r = swaps[self.swap].solid();
        [r.left + self.offset[0], r.top + self.offset[1]]
    }
}

fn touches([x, y]: [i32; 2], player: SolidRect) -> bool {
    let [x, y] = [x, y].map(i64::from);
    let [left, top, right, bottom] =
        [player.left, player.top, player.right, player.bottom].map(i64::from);
    if left < x + 8 && right > x - 8 && top < y + 1 && bottom > y - 3 {
        return true;
    }
    let dx = x - x.clamp(left, right);
    let dy = y - y.clamp(top, bottom);
    dx.abs() < 6 && dy.abs() < 6 && dx * dx + dy * dy < 36
}

impl RoomRun {
    pub fn temple_crystal_centers(&self) -> impl Iterator<Item = [i64; 2]> + '_ {
        self.temple_crystals.iter().map(|crystal| {
            let [x, y] = crystal.center(&self.swap_blocks).map(i64::from);
            [
                x + i64::from(self.bounds.left),
                y + i64::from(self.bounds.top),
            ]
        })
    }

    pub fn is_temple_crystal_respawn(&self) -> bool {
        self.temple_crystal_death && matches!(self.recovery, super::Recovery::Absent { .. })
    }

    pub(super) fn touches_temple_crystal(&self) -> bool {
        if self.temple_crystals.is_empty() {
            return false;
        }
        let x = self
            .actor
            .horizontal
            .position()
            .saturating_sub(self.bounds.left);
        let y = self
            .actor
            .vertical
            .axis
            .position()
            .saturating_sub(self.bounds.top);
        let player = SolidRect {
            left: x.saturating_sub(4),
            top: y.saturating_sub(self.collider_height()),
            right: x.saturating_add(4),
            bottom: y.saturating_sub(2),
        };
        self.temple_crystals
            .iter()
            .any(|crystal| touches(crystal.center(&self.swap_blocks), player))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn union_accepts_circle_and_wings_but_not_tangent() {
        let hurt = |left, top, right, bottom| SolidRect {
            left,
            top,
            right,
            bottom,
        };
        assert!(touches([0, 0], hurt(-4, -13, 4, -5)));
        assert!(!touches([0, 0], hurt(-4, -14, 4, -6)));
        assert!(touches([0, 0], hurt(7, -2, 15, 7)));
        assert!(!touches([0, 0], hurt(8, -2, 16, 7)));
        assert!(!touches([0, 0], hurt(6, -11, 14, -3)));
        assert!(!touches([0, 0], hurt(-4, 6, 4, 10)));
    }

    #[test]
    fn crystals_follow_only_their_own_swap_and_return() {
        let attrs = |x, y| vec![("x", Value::Int(x)), ("y", Value::Int(y))];
        let swap = |x, y, to_x, to_y| Node {
            name: "swapBlock",
            attributes: attrs(x, y)
                .into_iter()
                .chain([("width", Value::Int(16)), ("height", Value::Int(16))])
                .collect(),
            children: vec![Node {
                name: "node",
                attributes: attrs(to_x, to_y),
                children: vec![],
            }],
        };
        let spinner = |x, y, mounted| {
            let mut attributes = attrs(x, y);
            attributes.push(("attachToSolid", Value::Bool(mounted)));
            Node {
                name: "spinner",
                attributes,
                children: vec![],
            }
        };
        let room = Node {
            name: "level",
            attributes: vec![],
            children: vec![Node {
                name: "entities",
                attributes: vec![],
                children: vec![
                    swap(16, 32, 72, 32),
                    swap(96, 96, 96, 48),
                    spinner(24, 32, true),
                    spinner(96, 104, true),
                    spinner(28, 32, false),
                    spinner(32, 32, true),
                ],
            }],
        };
        let mut swaps = SwapBlock::load(&room).unwrap();
        let crystals = MountedCrystal::load(&room, &swaps).unwrap();
        let centers =
            |swaps: &[SwapBlock]| crystals.iter().map(|c| c.center(swaps)).collect::<Vec<_>>();
        let origin = [280, -78];
        assert_eq!(centers(&swaps), [[24, 32], [96, 104]]);
        swaps[0].dash();
        for _ in 0..35 {
            swaps[0].step(origin, super::super::REFERENCE_DT).unwrap();
        }
        assert_eq!(centers(&swaps), [[80, 32], [96, 104]]);
        for _ in 0..160 {
            swaps[0].step(origin, super::super::REFERENCE_DT).unwrap();
        }
        assert_eq!(centers(&swaps), [[24, 32], [96, 104]]);
    }
}
