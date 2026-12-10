//! Chapter-local timing for the first Core A-side Crystal Heart gate.
//!
//! The caller owns presentation timing, verified inventory and collision.
//! This controller starts at the first *eligible* gate update, not room entry.

use crate::map::{Map, Node, Value};

const REQUIRED: u8 = 4;
const DT: f32 = 0.016_666_7;
const RANGE: f32 = 80.0;
const TRAVEL: f32 = 24.0;
const FIRST_MOTION_AFTER_OPEN: u16 = 38;

/// The two measured solid bodies, in world pixels as `[left, top, right, bottom]`.
/// The lower solid stays present during and after opening and still supports feet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CoreGateSlabs {
    pub upper: [i32; 4],
    pub lower: [i32; 4],
}

/// Binds the chapter-local gate clock and its two measured solid bodies to an
/// actual decoded Core A-side entrance room. It does not modify room physics.
#[derive(Debug)]
pub struct CoreGateRoom {
    gate: CoreHeartGate,
    closed: CoreGateSlabs,
}

impl CoreGateRoom {
    /// Accept only the measured door in Core A's `lvl_02`. `count` is the
    /// independently verified active inventory, not the map's requirement.
    pub fn from_map(
        map: &Map<'_>,
        room_name: &str,
        count: Option<VerifiedHeartCount>,
    ) -> Option<Self> {
        if map.name != "9-Core" || room_name != "lvl_02" {
            return None;
        }
        let levels = gate_child(&map.root, "levels")?;
        let room = only(levels.children.iter().filter(|room| {
            room.name == "level"
                && matches!(gate_field(room, "name"), Some(Value::Text(name)) if name == room_name)
        }))?;
        let entities = gate_child(room, "entities")?;
        let door = gate_child(entities, "heartGemDoor")?;
        let deck = gate_child(door, "node")?;
        let x = gate_integer(door, "x")?;
        let y = gate_integer(door, "y")?;
        let right = x.checked_add(40)?;
        let bottom = y.checked_add(64)?;
        let room_height = gate_integer(room, "height")?;
        if gate_integer(door, "requires")? != i32::from(REQUIRED)
            || gate_integer(door, "width")? != 40
            || gate_integer(door, "height")? != 64
            || room_height != 184
            || x < 0
            || y < 0
            || x % 8 != 0
            || y % 8 != 0
            || gate_integer(deck, "x")? != x
            || gate_integer(deck, "y")? != y.checked_add(24)?
            || right > gate_integer(room, "width")?
            || bottom != room_height
        {
            return None;
        }
        let room_x = gate_integer(room, "x")?;
        let room_y = gate_integer(room, "y")?;
        let left = room_x.checked_add(x)?;
        let right = room_x.checked_add(right)?;
        // The native gate samples both proximity X values at its origin,
        // not at the midpoint of the two collision slabs.
        if left.unsigned_abs() > (1 << 24) || right.unsigned_abs() > (1 << 24) {
            return None;
        }
        let split = room_y.checked_add(y)?;
        let top_cap = room_y.checked_sub(32)?;
        let bottom_cap = room_y.checked_add(room_height)?.checked_add(28)?;
        // Preflight even the furthest bounds; `slabs` never clips a solid.
        top_cap.checked_sub(24)?;
        bottom_cap.checked_add(24)?;
        Some(Self {
            gate: CoreHeartGate::new(left as f32, left as f32, count)?,
            closed: CoreGateSlabs {
                upper: [left, top_cap, right, split],
                lower: [left, split, right, bottom_cap],
            },
        })
    }

    /// Advance the original controller only after the presentation is eligible.
    pub fn step(&mut self, player_x: Option<f32>) -> bool {
        self.gate.step(player_x)
    }

    pub fn sample(&self) -> GateSample {
        self.gate.sample()
    }

    pub fn slabs(&self) -> CoreGateSlabs {
        let mut slabs = self.closed;
        let sample = self.gate.sample();
        for i in [1, 3] {
            slabs.upper[i] += sample.upper_shift_y;
            slabs.lower[i] += sample.lower_shift_y;
        }
        slabs
    }
}

fn only<T>(mut matches: impl Iterator<Item = T>) -> Option<T> {
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

fn gate_child<'n, 'a>(parent: &'n Node<'a>, name: &str) -> Option<&'n Node<'a>> {
    only(parent.children.iter().filter(|node| node.name == name))
}

fn gate_field<'n, 'a>(node: &'n Node<'a>, name: &str) -> Option<&'n Value<'a>> {
    only(node.attributes.iter().filter(|(key, _)| *key == name)).map(|(_, value)| value)
}

fn gate_integer(node: &Node<'_>, name: &str) -> Option<i32> {
    match gate_field(node, name)? {
        Value::Byte(n) => Some(i32::from(*n)),
        Value::Short(n) => Some(i32::from(*n)),
        Value::Int(n) => Some(*n),
        _ => None,
    }
}

/// Snapshot of registered collectible hearts from the active slot.
/// Validation checks the range only: the provider must establish authority.
/// In particular, chapter-clear counts are not an inventory.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VerifiedHeartCount(u8);

impl VerifiedHeartCount {
    pub fn from_active_inventory(read_registered: impl FnOnce() -> Option<i32>) -> Option<Self> {
        u8::try_from(read_registered()?).ok().map(Self)
    }
}

/// Logical opening and physical movement are distinct; a consumer may use
/// the shifts to place two chapter-owned slabs, not to infer player clearance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GateSample {
    pub charge: f32,
    pub opened: bool,
    pub open_progress: f32,
    pub upper_shift_y: i32,
    pub lower_shift_y: i32,
}

#[derive(Clone, Copy, Debug)]
enum Phase {
    Evaluate,
    PipFrame,
    CheckThreshold,
    Anticipate,
    Moving(u16),
}

#[derive(Debug)]
pub struct CoreHeartGate {
    origin_x: f32,
    center_x: f32,
    hearts: u8,
    charge: f32,
    pause: f32,
    phase: Phase,
    travel_phase: f32,
}

impl CoreHeartGate {
    /// Unknown inventory keeps the gate closed. Create a fresh controller on
    /// any active-slot change; this controller cannot reuse a stored latch
    /// across profiles or accept a new count mid-opening.
    pub fn new(origin_x: f32, center_x: f32, count: Option<VerifiedHeartCount>) -> Option<Self> {
        (origin_x.is_finite() && center_x.is_finite()).then_some(Self {
            origin_x,
            center_x,
            hearts: count.map_or(0, |n| n.0.min(REQUIRED)),
            charge: 0.0,
            pause: 0.0,
            phase: Phase::Evaluate,
            travel_phase: 0.0,
        })
    }

    /// Advance one post-presentation fixed update. Pass the caller's observed
    /// actor X; this is not a request derived from input or collision contact.
    /// Returns true only on the first *logical* opening update.
    pub fn step(&mut self, player_x: Option<f32>) -> bool {
        if self.pause > 0.0 {
            self.pause -= DT;
            return false;
        }
        match self.phase {
            Phase::Moving(ref mut ticks) => {
                if self.travel_phase < 1.0 {
                    *ticks += 1;
                    if *ticks >= FIRST_MOTION_AFTER_OPEN {
                        self.travel_phase = (self.travel_phase + DT).min(1.0);
                    }
                }
                return false;
            }
            Phase::Anticipate => {
                self.phase = Phase::Moving(0);
                return true;
            }
            Phase::PipFrame => {
                self.phase = Phase::CheckThreshold;
                return false;
            }
            Phase::CheckThreshold if self.charge >= f32::from(REQUIRED) => {
                self.phase = Phase::Anticipate;
                self.pause = 0.5;
                return false;
            }
            Phase::Evaluate | Phase::CheckThreshold => {}
        }

        self.phase = Phase::CheckThreshold;
        let nearby =
            player_x.is_some_and(|x| x < self.origin_x && (x - self.center_x).abs() < RANGE);
        if nearby {
            let previous = self.charge as u8;
            let target = f32::from(self.hearts);
            self.charge = (self.charge + DT * f32::from(REQUIRED) * 0.8).min(target);
            if previous != self.charge as u8 {
                self.phase = Phase::PipFrame;
                self.pause = 0.1;
            }
        } else {
            self.charge = (self.charge - DT * f32::from(REQUIRED) * 4.0).max(0.0);
        }
        false
    }

    pub fn sample(&self) -> GateSample {
        let open_progress = f64::from(self.travel_phase).powi(3) as f32;
        let shift = (TRAVEL * open_progress).round_ties_even() as i32;
        GateSample {
            charge: self.charge,
            opened: matches!(self.phase, Phase::Moving(_)),
            open_progress,
            upper_shift_y: -shift,
            lower_shift_y: shift,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{borrow::Cow, cell::Cell};

    fn node(
        name: &'static str,
        attributes: Vec<(&'static str, Value<'static>)>,
        children: Vec<Node<'static>>,
    ) -> Node<'static> {
        Node {
            name,
            attributes,
            children,
        }
    }

    fn map_fixture() -> Map<'static> {
        let deck = node(
            "node",
            vec![("x", Value::Byte(40)), ("y", Value::Short(144))],
            vec![],
        );
        let door = node(
            "heartGemDoor",
            vec![
                ("x", Value::Byte(40)),
                ("y", Value::Short(120)),
                ("width", Value::Byte(40)),
                ("height", Value::Short(64)),
                ("requires", Value::Byte(4)),
            ],
            vec![deck],
        );
        let room = node(
            "level",
            vec![
                ("name", Value::Text(Cow::Borrowed("lvl_02"))),
                ("x", Value::Int(560)),
                ("y", Value::Int(-80)),
                ("width", Value::Short(128)),
                ("height", Value::Short(184)),
            ],
            vec![node("entities", vec![], vec![door])],
        );
        Map {
            name: "9-Core",
            root: node("Map", vec![], vec![node("levels", vec![], vec![room])]),
        }
    }

    #[test]
    fn map_gate_measures_strict_proximity_from_the_native_origin() {
        let map = map_fixture();
        let load = || {
            CoreGateRoom::from_map(
                &map,
                "lvl_02",
                VerifiedHeartCount::from_active_inventory(|| Some(4)),
            )
            .unwrap()
        };
        let just_inside_west = f32::from_bits(520.0_f32.to_bits() + 1);
        let just_inside_east = f32::from_bits(600.0_f32.to_bits() - 1);
        for (x, eligible) in [
            (519.0, false),
            (520.0, false),
            (just_inside_west, true),
            (526.0, true),
            (just_inside_east, true),
            (600.0, false),
            (601.0, false),
        ] {
            let mut gate = load();
            let closed = gate.slabs();
            assert!(!gate.step(Some(x)));
            assert_eq!(gate.sample().charge > 0.0, eligible, "x={x}");
            assert_eq!(gate.slabs(), closed);
        }

        for outside in [520.0, 600.0, 601.0] {
            let mut gate = load();
            let closed = gate.slabs();
            for _ in 0..8 {
                assert!(!gate.step(Some(526.0)));
            }
            let charge = gate.sample().charge;
            assert!(charge > 0.0);
            assert!(!gate.step(Some(outside)));
            assert!(gate.sample().charge < charge);
            assert!(!gate.step(Some(outside)));
            assert_eq!(gate.sample().charge, 0.0);
            assert!(!gate.step(Some(526.0)));
            assert!(gate.sample().charge > 0.0);
            assert_eq!(gate.slabs(), closed);
        }
    }

    #[test]
    fn map_binds_one_scoped_gate_to_two_supporting_solids_during_travel() {
        let map = map_fixture();
        let load = |count| CoreGateRoom::from_map(&map, "lvl_02", count).unwrap();
        let closed = CoreGateSlabs {
            upper: [600, -112, 640, 40],
            lower: [600, 40, 640, 132],
        };
        for count in [None, Some(3)] {
            let mut gate = load(VerifiedHeartCount::from_active_inventory(|| count));
            for _ in 0..400 {
                assert!(!gate.step(Some(570.0)));
                assert_eq!(gate.slabs(), closed);
            }
        }
        let mut gate = load(VerifiedHeartCount::from_active_inventory(|| Some(4)));
        assert_eq!(gate.slabs(), closed);
        assert!((1..=200).any(|_| gate.step(Some(570.0))));
        assert_eq!(gate.slabs(), closed);
        let overlaps =
            |[l, t, r, b]: [i32; 4], top, bottom| l < 616 && 608 < r && t < bottom && top < b;
        for age in 1..=97 {
            assert!(!gate.step(None));
            let now = gate.slabs();
            let shift = gate.sample().lower_shift_y;
            assert_eq!(now.upper, [600, -112 - shift, 640, 40 - shift]);
            assert_eq!(now.lower, [600, 40 + shift, 640, 132 + shift]);
            assert_eq!(overlaps(now.lower, 53, 64), age != 97);
        }
        // Feet touch the lower solid at its authored target; one more pixel down collides.
        let open = gate.slabs();
        assert!(!overlaps(open.upper, 53, 64) && !overlaps(open.lower, 53, 64));
        assert!(overlaps(open.lower, 54, 65));
        assert_eq!(
            load(VerifiedHeartCount::from_active_inventory(|| Some(3))).slabs(),
            closed
        );
    }

    #[test]
    fn map_gate_rejects_wrong_side_duplicates_bad_node_and_invalid_bounds() {
        let mut map = map_fixture();
        assert!(CoreGateRoom::from_map(&map, "lvl_a-00", None).is_none());
        map.name = "9H-Core";
        assert!(CoreGateRoom::from_map(&map, "lvl_02", None).is_none());

        for (attr, value) in [
            ("width", Value::Byte(39)),
            ("height", Value::Byte(63)),
            ("requires", Value::Byte(3)),
            ("x", Value::Int(i32::MAX)),
            ("y", Value::Int(-8)),
            ("x", Value::Float(40.0)),
        ] {
            let mut map = map_fixture();
            let door = &mut map.root.children[0].children[0].children[0].children[0];
            door.attributes
                .iter_mut()
                .find(|(k, _)| *k == attr)
                .unwrap()
                .1 = value;
            assert!(
                CoreGateRoom::from_map(&map, "lvl_02", None).is_none(),
                "{attr}"
            );
        }
        let mut map = map_fixture();
        map.root.children[0].children[0].children[0]
            .children
            .push(node("heartGemDoor", vec![], vec![]));
        assert!(CoreGateRoom::from_map(&map, "lvl_02", None).is_none());

        let mut map = map_fixture();
        let door = &mut map.root.children[0].children[0].children[0].children[0];
        door.attributes.push(("requires", Value::Byte(4)));
        assert!(CoreGateRoom::from_map(&map, "lvl_02", None).is_none());

        let mut map = map_fixture();
        let door = &mut map.root.children[0].children[0].children[0].children[0];
        door.children[0].attributes[1].1 = Value::Byte(145);
        assert!(CoreGateRoom::from_map(&map, "lvl_02", None).is_none());
        let door = &mut map.root.children[0].children[0].children[0].children[0];
        door.children[0].attributes[1].1 = Value::Byte(144);
        door.children.push(node("node", vec![], vec![]));
        assert!(CoreGateRoom::from_map(&map, "lvl_02", None).is_none());

        let mut map = map_fixture();
        map.root.children[0].children[0].attributes[2].1 = Value::Int(i32::MIN + 16);
        assert!(CoreGateRoom::from_map(&map, "lvl_02", None).is_none());
    }

    fn gate(count: Option<i32>) -> CoreHeartGate {
        CoreHeartGate::new(
            40.0,
            60.0,
            VerifiedHeartCount::from_active_inventory(|| count),
        )
        .unwrap()
    }

    #[test]
    fn provider_called_once_and_bad_or_missing_totals_fail_closed() {
        for input in [None, Some(-1), Some(256), Some(3)] {
            let calls = Cell::new(0);
            let count = VerifiedHeartCount::from_active_inventory(|| {
                calls.set(calls.get() + 1);
                input
            });
            let mut gate = CoreHeartGate::new(40.0, 60.0, count).unwrap();
            for _ in 0..400 {
                assert!(!gate.step(Some(0.0)));
            }
            assert_eq!(calls.get(), 1);
            let s = gate.sample();
            assert_eq!(s.charge, if input == Some(3) { 3.0 } else { 0.0 });
            assert!(!s.opened);
            assert_eq!((s.upper_shift_y, s.lower_shift_y), (0, 0));
        }
    }

    #[test]
    fn stationary_four_opens_once_then_moves_slabs_at_separate_boundaries() {
        let mut gate = gate(Some(4));
        assert!((1..=200).any(|_| gate.step(Some(0.0))));
        assert!(gate.sample().opened);
        assert_eq!(gate.sample().open_progress, 0.0);

        for age in 1..=97 {
            assert!(!gate.step(None));
            let s = gate.sample();
            assert_eq!(s.upper_shift_y, -s.lower_shift_y);
            match age {
                37 => assert_eq!((s.open_progress, s.lower_shift_y), (0.0, 0)),
                38 => assert!(s.open_progress > 0.0 && s.lower_shift_y == 0),
                53 => assert_eq!(s.lower_shift_y, 0),
                54 => assert_eq!(s.lower_shift_y, 1),
                96 => assert!(s.lower_shift_y < 24),
                97 => assert_eq!((s.open_progress, s.lower_shift_y), (1.0, 24)),
                _ => {}
            }
        }
        for _ in 0..100 {
            assert!(!gate.step(Some(0.0)));
            assert_eq!(gate.sample().lower_shift_y, 24);
        }
    }

    #[test]
    fn proximity_edges_are_strict_and_invalid_geometry_cannot_charge() {
        assert!(CoreHeartGate::new(f32::NAN, 60.0, None).is_none());
        assert!(CoreHeartGate::new(40.0, f32::INFINITY, None).is_none());
        let mut gate = gate(Some(4));
        for x in [None, Some(-20.0), Some(40.0), Some(65.0), Some(f32::NAN)] {
            for _ in 0..200 {
                assert!(!gate.step(x));
                assert_eq!(gate.sample().charge, 0.0);
            }
        }
        assert!(!gate.step(Some(-19.99)));
        assert!(gate.sample().charge > 0.0);
    }

    #[test]
    fn withdrawal_decays_charge_and_a_fresh_slot_has_no_latch() {
        let mut original = gate(Some(4));
        for _ in 0..24 {
            assert!(!original.step(Some(0.0)));
        }
        assert!(original.sample().charge >= 1.0);
        for _ in 0..20 {
            assert!(!original.step(None));
        }
        assert_eq!(original.sample().charge, 0.0);
        assert!((1..=200).any(|_| original.step(Some(0.0))));
        let mut other_slot = gate(Some(3));
        for _ in 0..400 {
            assert!(!other_slot.step(Some(0.0)));
        }
        assert_eq!(other_slot.sample().charge, 3.0);
        assert!(!other_slot.sample().opened);
    }
}
