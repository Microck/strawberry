//! Room-visit owner for the central Mirror Temple touch-switch gate.

use crate::{
    map::{Node, Value},
    room_collision::{coord, SolidRect},
};

const RADIUS: i64 = 15;
const READY_SECONDS: f32 = 0.5;
const OPEN_SECONDS: f32 = 0.2;

#[derive(Clone, Copy)]
enum GatePhase {
    Collecting(u8),
    PendingStart,
    Waiting(f32),
    Opening(f32),
    Open,
}

pub(crate) struct TempleC10Gate {
    closed: SolidRect,
    switches: Option<[[i32; 2]; 2]>,
    phase: GatePhase,
}

impl TempleC10Gate {
    pub(crate) fn load(room: &Node<'_>, width: i32, height: i32) -> Option<Self> {
        let entities = room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|g| &g.children);
        let mut gates = entities.clone().filter(|n| {
            n.name == "templeGate"
                && n.attributes.iter().any(|(key, value)| {
                    *key == "type" && matches!(value, Value::Text(kind) if kind == "TouchSwitches")
                })
        });
        let gate = gates.next()?;
        if gates.next().is_some()
            || gate.attributes.iter().filter(|(k, _)| *k == "type").count() != 1
        {
            return None;
        }
        let number = |n: &Node<'_>, key: &str| {
            (n.attributes.iter().filter(|(k, _)| *k == key).count() == 1)
                .then(|| coord(n, key))
                .flatten()
        };
        let left = number(gate, "x")?;
        let top = number(gate, "y")?;
        let h = number(gate, "height")?;
        let right = left.checked_add(8)?;
        let bottom = top.checked_add(h)?;
        if left < 0 || top < 0 || h <= 0 || right > width || bottom > height {
            return None;
        }
        let mut switches = entities.filter(|n| n.name == "touchSwitch");
        let owner = |switch: &Node<'_>| {
            let id = number(switch, "id")?;
            let x = number(switch, "x")?;
            let y = number(switch, "y")?;
            (id >= 0 && (0..width).contains(&x) && (0..height).contains(&y)).then_some((id, [x, y]))
        };
        let mut pair = || -> Option<[[i32; 2]; 2]> {
            let (a_id, a) = owner(switches.next()?)?;
            let (b_id, b) = owner(switches.next()?)?;
            (a_id != b_id && a != b && switches.next().is_none()).then_some([a, b])
        };
        Some(Self {
            closed: SolidRect {
                left,
                top,
                right,
                bottom,
            },
            switches: pair(),
            phase: GatePhase::Collecting(0),
        })
    }

    pub(crate) fn solid(&self) -> Option<SolidRect> {
        (!matches!(self.phase, GatePhase::Open)).then_some(self.closed)
    }

    pub(crate) fn step(&mut self, standing_feet: Option<[i64; 2]>, dt: f32) {
        self.phase = match self.phase {
            GatePhase::Collecting(mut seen) => {
                if let (Some(switches), Some([x, y])) = (self.switches, standing_feet) {
                    for (i, [sx, sy]) in switches.into_iter().enumerate() {
                        let dx = (i64::from(sx) - x).abs().saturating_sub(4).max(0);
                        let dy = (y - 11 - i64::from(sy)).max(i64::from(sy) - (y - 2)).max(0);
                        if dx < RADIUS && dy < RADIUS {
                            seen |= 1 << i;
                        }
                    }
                }
                if seen == 0b11 {
                    GatePhase::PendingStart
                } else {
                    GatePhase::Collecting(seen)
                }
            }
            // The first wait starts on the next live update. After decrementing
            // either wait, resume its work only on a subsequent live update.
            GatePhase::PendingStart => GatePhase::Waiting(READY_SECONDS),
            GatePhase::Waiting(remaining) if remaining <= 0.0 => GatePhase::Opening(OPEN_SECONDS),
            GatePhase::Waiting(remaining) => GatePhase::Waiting(remaining - dt),
            GatePhase::Opening(remaining) if remaining <= 0.0 => GatePhase::Open,
            GatePhase::Opening(remaining) => GatePhase::Opening(remaining - dt),
            GatePhase::Open => GatePhase::Open,
        };
    }
}
