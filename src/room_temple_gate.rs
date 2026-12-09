//! Room-scoped Mirror Temple switches, gate collision, and persistence.

use super::RoomRun;
use crate::{
    locomotion::NormalLocomotion,
    map::{Node, Value},
    room_collision::{coord, SolidRect},
    terrain::TerrainError,
};

const OPEN_TICKS: u8 = 23;

pub(super) struct TemplePassage {
    switch: SolidRect,
    gate: SolidRect,
    opened_after: Option<u8>,
}

impl TemplePassage {
    pub(super) fn load(room: &Node<'_>) -> Result<Option<Self>, TerrainError> {
        Self::load_oriented(room, false)
    }

    pub(super) fn load_floor(room: &Node<'_>) -> Result<Option<Self>, TerrainError> {
        Self::load_oriented(room, true)
    }

    fn load_oriented(room: &Node<'_>, floor: bool) -> Result<Option<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid Mirror Temple passage switch or gate");
        let entities = room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|group| &group.children);
        let switch_kind = if floor { "dashSwitchV" } else { "dashSwitchH" };
        let mut switches = entities.clone().filter(|entity| entity.name == switch_kind);
        let mut gates = entities.filter(|entity| entity.name == "templeGate");
        let (switch, gate) = match (switches.next(), gates.next()) {
            (Some(switch), Some(gate)) => (switch, gate),
            (None, None) => return Ok(None),
            _ => return Err(BAD),
        };
        let flag = |node: &Node<'_>, name, value| {
            node.attributes
                .iter()
                .any(|(k, v)| *k == name && *v == Value::Bool(value))
        };
        if switches.next().is_some()
            || gates.next().is_some()
            || !flag(switch, if floor { "ceiling" } else { "leftSide" }, false)
            || !flag(switch, "persistent", true)
            || !gate.attributes.iter().any(|(k, v)| {
                *k == "type" && matches!(v, Value::Text(kind) if kind == "NearestSwitch")
            })
        {
            return Err(BAD);
        }
        let rect = |node, width: i32, height: i32| {
            let left = coord(node, "x").ok_or(BAD)?;
            let top = coord(node, "y").ok_or(BAD)?;
            Ok(SolidRect {
                left,
                top,
                right: left.checked_add(width).ok_or(BAD)?,
                bottom: top.checked_add(height).ok_or(BAD)?,
            })
        };
        Ok(Some(Self {
            switch: if floor {
                rect(switch, 16, 8)?
            } else {
                rect(switch, 8, 16)?
            },
            gate: rect(
                gate,
                8,
                coord(gate, "height")
                    .filter(|h| (1..=256).contains(h))
                    .ok_or(BAD)?,
            )?,
            opened_after: None,
        }))
    }

    pub(super) fn solids(&self) -> [Option<SolidRect>; 2] {
        [
            (self.opened_after.is_none()).then_some(self.switch),
            (self.opened_after != Some(0)).then_some(self.gate),
        ]
    }
}

impl RoomRun {
    /// Closed Temple gate and undepressed switch, with world-space rectangles.
    pub fn temple_passage_markers(&self) -> impl Iterator<Item = [i64; 4]> + '_ {
        let [x, y] = [i64::from(self.bounds.left), i64::from(self.bounds.top)];
        self.collision
            .temple_passage_solids
            .iter()
            .flatten()
            .map(move |rect| {
                [
                    x + i64::from(rect.left),
                    y + i64::from(rect.top),
                    x + i64::from(rect.right),
                    y + i64::from(rect.bottom),
                ]
            })
    }

    pub(super) fn press_temple_gate_switch(&mut self) -> bool {
        if self.name != "lvl_a-00" {
            return false;
        }
        let Some(gate) = &mut self.temple_gate else {
            return false;
        };
        let Some(x) = self
            .actor
            .horizontal
            .position()
            .checked_sub(self.bounds.left)
        else {
            return false;
        };
        let Some(y) = self
            .actor
            .vertical
            .axis
            .position()
            .checked_sub(self.bounds.top)
        else {
            return false;
        };
        let height = if self.grip.crouched { 6 } else { 11 };
        if gate.opened_after.is_some()
            || x.checked_add(4) != Some(gate.switch.left)
            || y <= gate.switch.top
            || y.saturating_sub(height) >= gate.switch.bottom
        {
            return false;
        }
        gate.opened_after = Some(OPEN_TICKS);
        self.temple_switch_pressed = true;
        self.collision.temple_passage_solids[..2].copy_from_slice(&gate.solids());
        true
    }

    pub(super) fn press_temple_floor_switch(&mut self, actor: NormalLocomotion) {
        if self.name != "lvl_a-08" {
            return;
        }
        let Some(gate) = &mut self.temple_gate else {
            return;
        };
        let x = i64::from(actor.horizontal.position()) - i64::from(self.bounds.left);
        let y = i64::from(actor.vertical.axis.position()) - i64::from(self.bounds.top);
        if gate.opened_after.is_none()
            && y == i64::from(gate.switch.top)
            && x + 4 > i64::from(gate.switch.left)
            && x - 4 < i64::from(gate.switch.right)
        {
            gate.opened_after = Some(OPEN_TICKS);
            self.temple_floor_pressed = true;
            self.collision.temple_passage_solids[..2].copy_from_slice(&gate.solids());
        }
    }

    pub(super) fn advance_temple_gate(&mut self) {
        if let Some(gate) = &mut self.temple_gate {
            gate.opened_after = gate.opened_after.map(|ticks| ticks.saturating_sub(1));
            self.collision.temple_passage_solids[..2].copy_from_slice(&gate.solids());
        }
        if let Some(gates) = &mut self.temple_ceiling {
            for pair in &mut gates.pairs {
                pair.opened_after = pair.opened_after.map(|ticks| ticks.saturating_sub(1));
            }
            self.collision.temple_passage_solids = gates.solids();
        }
    }

    pub(super) fn inherit_temple_gate(&mut self, previous: &RoomRun) {
        self.temple_switch_pressed = previous.temple_switch_pressed;
        self.temple_floor_pressed = previous.temple_floor_pressed;
        self.temple_ceiling_pressed = previous.temple_ceiling_pressed;
        if let Some(gates) = &mut self.temple_ceiling {
            for (pair, pressed) in gates.pairs.iter_mut().zip(self.temple_ceiling_pressed) {
                pair.opened_after = pressed.then_some(0);
            }
            self.collision.temple_passage_solids = gates.solids();
        }
        if self.name == "lvl_a-00" && self.temple_switch_pressed
            || self.name == "lvl_a-08" && self.temple_floor_pressed
        {
            if let Some(gate) = &mut self.temple_gate {
                gate.opened_after = Some(0);
                self.collision.temple_passage_solids[..2].copy_from_slice(&gate.solids());
            }
        }
    }
}

/// The distinct west gate in the second chamber initially leaves the entrance clear.
pub(super) struct TempleBehindGate {
    solid: SolidRect,
    closure_x: i32,
    closed: bool,
}

impl TempleBehindGate {
    pub(super) fn load(room: &Node<'_>) -> Result<Option<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid Temple return gate");
        let mut candidates =
            room.children
                .iter()
                .filter(|n| n.name == "entities")
                .flat_map(|group| &group.children)
                .filter(|entity| {
                    entity.name == "templeGate" && entity.attributes.iter().any(|(key, value)| {
                        *key == "type"
                            && matches!(value, Value::Text(value) if value == "CloseBehindPlayer")
                    })
                });
        let Some(gate) = candidates.next() else {
            return Ok(None);
        };
        if candidates.next().is_some() {
            return Err(BAD);
        }
        let left = coord(gate, "x").ok_or(BAD)?;
        let top = coord(gate, "y").ok_or(BAD)?;
        let height = coord(gate, "height")
            .filter(|h| (1..=256).contains(h))
            .ok_or(BAD)?;
        let right = left.checked_add(8).ok_or(BAD)?;
        let bottom = top.checked_add(height).ok_or(BAD)?;
        Ok(Some(Self {
            solid: SolidRect {
                left,
                top,
                right,
                bottom,
            },
            closure_x: right.checked_add(8).ok_or(BAD)?,
            closed: false,
        }))
    }
}

impl RoomRun {
    pub(super) fn advance_temple_behind_gate(&mut self) {
        let Some(gate) = &mut self.temple_behind_gate else {
            return;
        };
        let Some(x) = self
            .actor
            .horizontal
            .position()
            .checked_sub(self.bounds.left)
        else {
            return;
        };
        if !gate.closed && x > gate.closure_x {
            gate.closed = true;
            self.collision.temple_passage_solids[1] = Some(gate.solid);
        }
    }
}

/// The two independent upward switches in a-05, paired to their nearest gates.
pub(super) struct CeilingPassages {
    pairs: [TemplePassage; 2],
}

impl CeilingPassages {
    pub(super) fn load(room: &Node<'_>) -> Result<Option<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid Temple ceiling switch or gate");
        let entities = room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|group| &group.children);
        let switches: Vec<_> = entities
            .clone()
            .filter(|entity| entity.name == "dashSwitchV")
            .collect();
        if switches.is_empty() {
            return Ok(None);
        }
        let gates: Vec<_> = entities
            .filter(|entity| {
                entity.name == "templeGate"
                    && entity.attributes.iter().any(|(key, value)| {
                        *key == "type"
                            && matches!(value, Value::Text(value) if value == "NearestSwitch")
                    })
            })
            .collect();
        let flag = |node: &Node<'_>, name| {
            node.attributes
                .iter()
                .any(|(key, value)| *key == name && *value == Value::Bool(true))
        };
        if switches.len() != 2
            || gates.len() != 2
            || switches
                .iter()
                .any(|switch| !flag(switch, "ceiling") || !flag(switch, "persistent"))
        {
            return Err(BAD);
        }
        let rect = |node, width, height| {
            let left = coord(node, "x").ok_or(BAD)?;
            let top = coord(node, "y").ok_or(BAD)?;
            Ok(SolidRect {
                left,
                top,
                right: left.checked_add(width).ok_or(BAD)?,
                bottom: top.checked_add(height).ok_or(BAD)?,
            })
        };
        let gate_rect = |node| {
            rect(
                node,
                8,
                coord(node, "height")
                    .filter(|h| (1..=256).contains(h))
                    .ok_or(BAD)?,
            )
        };
        let gate_rects = [gate_rect(gates[0])?, gate_rect(gates[1])?];
        let mut switch_rects = [rect(switches[0], 16, 8)?, rect(switches[1], 16, 8)?];
        switch_rects.sort_by_key(|switch| (switch.left, switch.top));
        let nearest = |switch: SolidRect| {
            let distance = |gate: SolidRect| {
                let x = i128::from(switch.left) - i128::from(gate.left);
                let y = i128::from(switch.top) - i128::from(gate.top);
                x * x + y * y
            };
            let (a, b) = (distance(gate_rects[0]), distance(gate_rects[1]));
            (a != b).then_some(usize::from(b < a)).ok_or(BAD)
        };
        let assigned = [nearest(switch_rects[0])?, nearest(switch_rects[1])?];
        if assigned[0] == assigned[1] {
            return Err(BAD);
        }
        Ok(Some(Self {
            pairs: std::array::from_fn(|i| TemplePassage {
                switch: switch_rects[i],
                gate: gate_rects[assigned[i]],
                opened_after: None,
            }),
        }))
    }

    pub(super) fn solids(&self) -> [Option<SolidRect>; 4] {
        let [a, b] = self.pairs[0].solids();
        let [c, d] = self.pairs[1].solids();
        [a, b, c, d]
    }
}

impl RoomRun {
    pub(super) fn press_temple_ceiling_switch(&mut self, actor: NormalLocomotion, crouched: bool) {
        let Some(gates) = &mut self.temple_ceiling else {
            return;
        };
        let x = i64::from(actor.horizontal.position()) - i64::from(self.bounds.left);
        let top = i64::from(actor.vertical.axis.position())
            - i64::from(self.bounds.top)
            - if crouched { 6 } else { 11 };
        for (pair, pressed) in gates.pairs.iter_mut().zip(&mut self.temple_ceiling_pressed) {
            if pair.opened_after.is_none()
                && top == i64::from(pair.switch.bottom)
                && x + 4 > i64::from(pair.switch.left)
                && x - 4 < i64::from(pair.switch.right)
            {
                pair.opened_after = Some(OPEN_TICKS);
                *pressed = true;
            }
        }
        self.collision.temple_passage_solids = gates.solids();
    }
}
