//! The first Mirror Temple red-booster switch and its adjacent gate.

use super::RoomRun;
use crate::{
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
        const BAD: TerrainError = TerrainError("invalid Mirror Temple passage switch or gate");
        let entities = room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|group| &group.children);
        let mut switches = entities
            .clone()
            .filter(|entity| entity.name == "dashSwitchH");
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
            || !flag(switch, "leftSide", false)
            || !flag(switch, "persistent", true)
            || !gate.attributes.iter().any(|(k, v)| {
                *k == "type" && matches!(v, Value::Text(kind) if kind == "NearestSwitch")
            })
        {
            return Err(BAD);
        }
        let rect = |node, height: i32| {
            let left = coord(node, "x").ok_or(BAD)?;
            let top = coord(node, "y").ok_or(BAD)?;
            Ok(SolidRect {
                left,
                top,
                right: left.checked_add(8).ok_or(BAD)?,
                bottom: top.checked_add(height).ok_or(BAD)?,
            })
        };
        Ok(Some(Self {
            switch: rect(switch, 16)?,
            gate: rect(
                gate,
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
        self.collision.temple_passage_solids = gate.solids();
        true
    }

    pub(super) fn advance_temple_gate(&mut self) {
        if let Some(gate) = &mut self.temple_gate {
            gate.opened_after = gate.opened_after.map(|ticks| ticks.saturating_sub(1));
            self.collision.temple_passage_solids = gate.solids();
        }
    }

    pub(super) fn inherit_temple_gate(&mut self, previous: &RoomRun) {
        self.temple_switch_pressed = previous.temple_switch_pressed;
        if self.temple_switch_pressed {
            if let Some(gate) = &mut self.temple_gate {
                gate.opened_after = Some(0);
                self.collision.temple_passage_solids = gate.solids();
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
