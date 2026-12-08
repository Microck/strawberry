//! Nonpersistent, player-activated gates in the Old Site and Resort.

use crate::{
    map::{Node, Value},
    room_collision::{coord, SolidRect},
    room_run::REFERENCE_DT,
    terrain::TerrainError,
};

const WINDUP: u8 = 44;
const TRAVEL: f32 = 2.0;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SwitchGate {
    switches: Vec<(SolidRect, bool)>,
    origin: SolidRect,
    target: [i32; 2],
    delay: Option<u8>,
    remaining: f32,
}

impl SwitchGate {
    pub(crate) fn load(room: &Node<'_>) -> Result<Option<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid touch-switch gate geometry");
        let entities = || {
            room.children
                .iter()
                .filter(|n| n.name == "entities")
                .flat_map(|n| &n.children)
        };
        let switches = entities().filter(|n| n.name == "touchSwitch");
        let mut gates = entities().filter(|n| n.name == "switchGate");
        let Some(gate) = gates.next() else {
            if switches.count() == 0 {
                return Ok(None);
            }
            return Err(BAD);
        };
        if gates.next().is_some()
            || gate
                .attributes
                .iter()
                .any(|(name, value)| *name == "persistent" && !matches!(value, Value::Bool(false)))
        {
            return Err(BAD);
        }
        let rect = |left: i32, top: i32, w: i32, h: i32| {
            if !(1..=16_384).contains(&w) || !(1..=16_384).contains(&h) {
                return None;
            }
            Some(SolidRect {
                left,
                top,
                right: left.checked_add(w)?,
                bottom: top.checked_add(h)?,
            })
        };
        let xy = |n: &Node<'_>| Some([coord(n, "x")?, coord(n, "y")?]);
        let switches = switches
            .take(17)
            .map(|switch| {
                let [x, y] = xy(switch).ok_or(BAD)?;
                rect(
                    x.checked_sub(8).ok_or(BAD)?,
                    y.checked_sub(8).ok_or(BAD)?,
                    16,
                    16,
                )
                .map(|rect| (rect, false))
                .ok_or(BAD)
            })
            .collect::<Result<Vec<_>, _>>()?;
        if switches.is_empty() || switches.len() > 16 {
            return Err(BAD);
        }
        let [left, top] = xy(gate).ok_or(BAD)?;
        let width = coord(gate, "width").ok_or(BAD)?;
        let height = coord(gate, "height").ok_or(BAD)?;
        let origin = rect(left, top, width, height).ok_or(BAD)?;
        let mut nodes = gate.children.iter().filter(|n| n.name == "node");
        let target = xy(nodes.next().ok_or(BAD)?).ok_or(BAD)?;
        let [tx, ty] = target;
        if nodes.next().is_some()
            || rect(tx, ty, width, height).is_none()
            || left.abs_diff(tx) > 16_384
            || top.abs_diff(ty) > 16_384
            || [left, top, tx, ty]
                .into_iter()
                .any(|v| v.unsigned_abs() > 1_000_000)
        {
            return Err(BAD);
        }
        Ok(Some(Self {
            switches,
            origin,
            target,
            delay: None,
            remaining: TRAVEL,
        }))
    }

    pub(crate) fn controls(&self) -> impl Iterator<Item = (SolidRect, bool)> + '_ {
        self.switches.iter().copied()
    }

    pub(crate) fn origin(&self) -> SolidRect {
        self.origin
    }

    pub(crate) fn solid(&self) -> SolidRect {
        let q = self.remaining / TRAVEL;
        let progress = 1.0 - q * q * q;
        let delta = |from: i32, to: i32| ((to - from) as f32 * progress).round_ties_even() as i32;
        let dx = delta(self.origin.left, self.target[0]);
        let dy = delta(self.origin.top, self.target[1]);
        SolidRect {
            left: self.origin.left + dx,
            top: self.origin.top + dy,
            right: self.origin.right + dx,
            bottom: self.origin.bottom + dy,
        }
    }

    pub(crate) fn step(&mut self, player: SolidRect) {
        match self.delay {
            None => {
                for (switch, active) in &mut self.switches {
                    *active |=
                        switch.overlaps(player.left, player.top, player.right, player.bottom);
                }
                if self.switches.iter().all(|(_, active)| *active) {
                    self.delay = Some(WINDUP);
                }
            }
            Some(0) => self.remaining = (self.remaining - REFERENCE_DT).max(0.0),
            Some(ticks) => self.delay = Some(ticks - 1),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::Node;

    fn point(name: &'static str, x: i32, y: i32) -> Node<'static> {
        Node {
            name,
            attributes: vec![("x", Value::Int(x)), ("y", Value::Int(y))],
            children: Vec::new(),
        }
    }

    #[test]
    fn switch_latches_and_gate_moves_after_the_windup() {
        let switch = point("touchSwitch", 16, 152);
        let mut gate = point("switchGate", 112, 48);
        gate.attributes
            .extend([("width", Value::Int(40)), ("height", Value::Int(24))]);
        gate.children.push(point("node", 112, 104));
        let room = Node {
            name: "level",
            attributes: Vec::new(),
            children: vec![Node {
                name: "entities",
                attributes: Vec::new(),
                children: vec![switch, gate],
            }],
        };
        let mut mechanism = SwitchGate::load(&room).unwrap().unwrap();
        let outside = SolidRect {
            left: 24,
            top: 146,
            right: 32,
            bottom: 157,
        };
        let inside = SolidRect {
            left: 23,
            ..outside
        };
        mechanism.step(outside);
        assert!(!mechanism.controls().next().unwrap().1);
        mechanism.step(inside);
        assert!(mechanism.controls().next().unwrap().1);
        for _ in 0..WINDUP {
            mechanism.step(outside);
            assert_eq!(mechanism.solid().top, 48);
        }
        mechanism.step(outside);
        assert_eq!(mechanism.solid().top, 49);
        for _ in 0..120 {
            mechanism.step(outside);
        }
        assert_eq!(
            mechanism.solid(),
            SolidRect {
                left: 112,
                top: 104,
                right: 152,
                bottom: 128
            }
        );
    }
    #[test]
    fn opening_waits_for_every_switch_and_remembers_earlier_contacts() {
        let first = SolidRect {
            left: 8,
            top: 8,
            right: 24,
            bottom: 24,
        };
        let second = SolidRect {
            left: 64,
            top: 64,
            right: 80,
            bottom: 80,
        };
        let mut gate = SwitchGate {
            switches: vec![(first, false), (second, false)],
            origin: first,
            target: [8, 24],
            delay: None,
            remaining: TRAVEL,
        };
        gate.step(first);
        assert!(gate.controls().next().unwrap().1);
        assert!(!gate.controls().nth(1).unwrap().1);
        for _ in 0..180 {
            gate.step(first);
        }
        assert_eq!(gate.solid(), first);
        gate.step(second);
        assert!(gate.controls().all(|(_, active)| active));
        for _ in 0..180 {
            gate.step(second);
        }
        assert_eq!(gate.solid().top, 24);
    }
}
