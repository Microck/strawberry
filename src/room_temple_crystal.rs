//! Scoped crystal hazards, separate from the Resort dust entities.

use super::{coord, Node, RoomRun, SolidRect, SwapBlock, TerrainError, Value};

#[derive(Debug)]
pub(super) enum TempleCrystal {
    SwapMounted { swap: usize, offset: [i32; 2] },
    Stationary([i32; 2]),
}

impl TempleCrystal {
    pub(super) fn load(
        map: &str,
        name: &str,
        room: &Node<'_>,
        swaps: &[SwapBlock],
    ) -> Result<Vec<Self>, TerrainError> {
        match (map, name) {
            ("5-MirrorTemple", "lvl_a-01") => {
                // Only this contact, beside the northward approach, has a
                // paired reference hit and near-miss. Leave its neighbors out.
                Self::load_stationary(room, [1784, -224])
            }
            ("5-MirrorTemple", "lvl_a-05") => Self::load_mounted(room, swaps),
            ("5-MirrorTemple", "lvl_a-08") => {
                // Both of these floor-level spinners have independent
                // contact controls. The ceiling row is not yet covered.
                let mut crystals = Self::load_stationary(room, [1832, -536])?;
                crystals.extend(Self::load_stationary(room, [1848, -536])?);
                Ok(crystals)
            }
            ("5-MirrorTemple", "lvl_b-01") => {
                let mut crystals = Vec::new();
                for x in [2856, 2872, 2888] {
                    crystals.extend(Self::load_stationary(room, [x, -112])?);
                }
                Ok(crystals)
            }
            ("5-MirrorTemple", "lvl_b-03") => {
                // Measured entry contacts and the two crystals overlapping
                // the straight third-booster departure at the east mouth.
                let mut crystals = Self::load_stationary(room, [3736, -480])?;
                crystals.extend(Self::load_stationary(room, [3688, -504])?);
                for y in [-624, -608] {
                    crystals.extend(Self::load_stationary(room, [3824, y])?);
                }
                Ok(crystals)
            }
            ("5-MirrorTemple", "lvl_b-04") => {
                // Only the two measured contacts at the base of the shaft.
                let mut crystals = Self::load_stationary(room, [3984, -608])?;
                crystals.extend(Self::load_stationary(room, [4016, -608])?);
                Ok(crystals)
            }
            ("5-MirrorTemple", "lvl_b-07") => {
                // Both measured early approaches hit this east-opening crystal.
                Self::load_stationary(room, [3752, -704])
            }
            ("5-MirrorTemple", "lvl_b-13") => {
                // The center column and the pair beside the upper swap
                // block have separate controls; leave the wall rows out.
                let mut crystals = Vec::new();
                for y in [80, 96, 112] {
                    crystals.extend(Self::load_stationary(room, [4640, y])?);
                }
                for y in [16, 24] {
                    crystals.extend(Self::load_stationary(room, [4664, y])?);
                }
                Ok(crystals)
            }
            ("5-MirrorTemple", "lvl_c-01c") => {
                // The two stationary crystals guard the red booster's east
                // approach. The higher diagonal flight clears both.
                let mut crystals = Self::load_stationary(room, [296, 2544])?;
                crystals.extend(Self::load_stationary(room, [296, 2560])?);
                Ok(crystals)
            }
            ("7-Summit", "lvl_a-00") => {
                // The first verified contact is the second crystal on the
                // opening ledge. Other Summit crystals stay out of scope.
                Self::load_stationary(room, [176, -184])
            }
            _ => Ok(Vec::new()),
        }
    }

    fn load_stationary(room: &Node<'_>, at: [i32; 2]) -> Result<Vec<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid Temple crystal position");
        let local = |key, world: i32| world.checked_sub(coord(room, key).ok_or(BAD)?).ok_or(BAD);
        let [x, y] = [local("x", at[0])?, local("y", at[1])?];
        Ok(Self::spinners(room)
            .find(|n| !Self::attached(n) && coord(n, "x") == Some(x) && coord(n, "y") == Some(y))
            .map(|_| Self::Stationary([x, y]))
            .into_iter()
            .collect())
    }

    fn spinners<'a, 'b>(room: &'a Node<'b>) -> impl Iterator<Item = &'a Node<'b>> {
        room.children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|group| &group.children)
            .filter(|n| n.name == "spinner")
    }

    fn attached(n: &Node<'_>) -> bool {
        n.attributes
            .iter()
            .any(|(key, value)| *key == "attachToSolid" && matches!(value, Value::Bool(true)))
    }

    fn load_mounted(room: &Node<'_>, swaps: &[SwapBlock]) -> Result<Vec<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid Temple crystal mount");
        let mut crystals = Vec::new();
        for entity in Self::spinners(room).filter(|n| Self::attached(n)) {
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
                crystals.push(Self::SwapMounted {
                    swap,
                    offset: [x - r.left, y - r.top],
                });
            }
        }
        Ok(crystals)
    }

    fn center(&self, swaps: &[SwapBlock]) -> [i32; 2] {
        match *self {
            Self::Stationary(at) => at,
            Self::SwapMounted { swap, offset } => {
                let r = swaps[swap].solid();
                [r.left + offset[0], r.top + offset[1]]
            }
        }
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
    pub(super) fn hazard_retry(
        &self,
        map: &crate::map::Map<'_>,
        level: &Node<'_>,
        crystal: bool,
    ) -> Result<[i32; 2], TerrainError> {
        if crystal && (map.name, self.name.as_str()) == ("7-Summit", "lvl_a-00") {
            // The authored checkpoint trigger may have advanced during the
            // approach. A crystal uses the currently selected retry point.
            return self
                .spike_respawn_point()
                .ok_or(TerrainError("missing Summit crystal respawn point"));
        }
        super::nearest_spawn(level, self.bounds, self.entry)
            .ok_or(TerrainError("missing hazard respawn point"))
    }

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
    fn upper_passage_loads_only_the_two_reference_checked_floor_spinners() {
        let spinner = |x, y| Node {
            name: "spinner",
            attributes: vec![("x", Value::Int(x)), ("y", Value::Int(y))],
            children: vec![],
        };
        let room = Node {
            name: "level",
            attributes: vec![("x", Value::Int(1800)), ("y", Value::Int(-560))],
            children: vec![Node {
                name: "entities",
                attributes: vec![],
                children: vec![
                    spinner(32, 24),
                    spinner(48, 24),
                    spinner(64, 24),
                    spinner(32, 8),
                ],
            }],
        };
        let crystals = TempleCrystal::load("5-MirrorTemple", "lvl_a-08", &room, &[]).unwrap();
        assert_eq!(
            crystals
                .iter()
                .map(|spinner| spinner.center(&[]))
                .collect::<Vec<_>>(),
            [[32, 24], [48, 24]]
        );
        assert!(TempleCrystal::load("synthetic", "lvl_a-08", &room, &[])
            .unwrap()
            .is_empty());
    }

    #[test]
    fn temple_shaft_crystals_block_level_flight_but_leave_the_high_route_open() {
        let spinner = |x, y, mounted| Node {
            name: "spinner",
            attributes: vec![
                ("x", Value::Int(x)),
                ("y", Value::Int(y)),
                ("attachToSolid", Value::Bool(mounted)),
            ],
            children: vec![],
        };
        // Synthetic room with a shifted origin and unrelated neighbors.
        let mut room = Node {
            name: "level",
            attributes: vec![("x", Value::Int(264)), ("y", Value::Int(2520))],
            children: vec![Node {
                name: "entities",
                attributes: vec![],
                children: vec![
                    spinner(32, 40, false),
                    spinner(32, 24, false),
                    spinner(32, 8, false),
                    spinner(48, 24, false),
                ],
            }],
        };
        let load = |map, name, room: &Node<'_>| TempleCrystal::load(map, name, room, &[]).unwrap();
        let pair = load("5-MirrorTemple", "lvl_c-01c", &room);
        let centers = pair.iter().map(|c| c.center(&[])).collect::<Vec<_>>();
        assert_eq!(centers, [[32, 24], [32, 40]]);
        let hits = |feet| {
            let player = SolidRect {
                left: 28,
                right: 36,
                top: feet - 11,
                bottom: feet - 2,
            };
            centers.iter().any(|&center| touches(center, player))
        };
        assert!(hits(39));
        assert!(hits(31));
        assert!(!hits(16));
        assert!(load("5H-MirrorTemple", "lvl_c-01c", &room).is_empty());
        assert!(load("5-MirrorTemple", "lvl_c-01b", &room).is_empty());

        room.children[0].children[0] = spinner(32, 40, true);
        room.children[0].children.remove(1);
        assert!(load("5-MirrorTemple", "lvl_c-01c", &room).is_empty());
    }

    #[test]
    fn summit_opening_loads_only_the_measured_second_spinner() {
        let spinner = |x, y, attached| Node {
            name: "spinner",
            attributes: vec![
                ("x", Value::Int(x)),
                ("y", Value::Int(y)),
                ("attachToSolid", Value::Bool(attached)),
            ],
            children: vec![],
        };
        let room = |measured_attached| Node {
            name: "level",
            attributes: vec![("x", Value::Int(144)), ("y", Value::Int(-224))],
            children: vec![Node {
                name: "entities",
                attributes: vec![],
                children: vec![
                    spinner(16, 40, false),
                    spinner(32, 40, measured_attached),
                    spinner(48, 40, false),
                ],
            }],
        };
        let centers = TempleCrystal::load("7-Summit", "lvl_a-00", &room(false), &[])
            .unwrap()
            .iter()
            .map(|spinner| spinner.center(&[]))
            .collect::<Vec<_>>();
        assert_eq!(centers, [[32, 40]]);
        assert!(
            TempleCrystal::load("7H-Summit", "lvl_a-00", &room(false), &[])
                .unwrap()
                .is_empty()
        );
        assert!(
            TempleCrystal::load("7-Summit", "lvl_a-01", &room(false), &[])
                .unwrap()
                .is_empty()
        );
        assert!(
            TempleCrystal::load("7-Summit", "lvl_a-00", &room(true), &[])
                .unwrap()
                .is_empty()
        );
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
        let crystals = TempleCrystal::load_mounted(&room, &swaps).unwrap();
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
    #[test]
    fn depths_entrance_loads_only_the_measured_unmounted_row() {
        let spinner = |x, y, attached| Node {
            name: "spinner",
            attributes: vec![
                ("x", Value::Int(x)),
                ("y", Value::Int(y)),
                ("attachToSolid", Value::Bool(attached)),
            ],
            children: vec![],
        };
        let room = Node {
            name: "level",
            attributes: vec![("x", Value::Int(2824)), ("y", Value::Int(-280))],
            children: vec![Node {
                name: "entities",
                attributes: vec![],
                children: vec![
                    spinner(32, 168, false),
                    spinner(48, 168, false),
                    spinner(64, 168, false),
                    spinner(64, 168, true),
                    spinner(80, 168, false),
                ],
            }],
        };
        let centers = TempleCrystal::load("5-MirrorTemple", "lvl_b-01", &room, &[])
            .unwrap()
            .iter()
            .map(|crystal| crystal.center(&[]))
            .collect::<Vec<_>>();
        assert_eq!(centers, [[32, 168], [48, 168], [64, 168]]);
        assert!(TempleCrystal::load("6-Reflection", "lvl_b-01", &room, &[])
            .unwrap()
            .is_empty());
    }
}
