//! Chapter-local key pickup, lock approach, and delayed opening.

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    map::Node,
    room_collision::{coord, RoomCollision, SolidRect},
    terrain::TerrainError,
};

// A conservative fixed-rate preview of the key flying, turning and opening.
const OPENING_TICKS: u8 = 115;
// Active updates in the staged ordinary walk to the Temple lock. This
// separates inventory use from collision release, not the key animation.
const TEMPLE_CONSUME_TICK: u8 = 73;
const TEMPLE_PASSABLE_TICK: u8 = 139;

#[derive(Clone, Copy, Debug)]
enum LockTiming {
    Resort,
    Temple,
    Depths,
}

impl LockTiming {
    fn ticks(self) -> (u8, u8) {
        match self {
            Self::Resort => (OPENING_TICKS, OPENING_TICKS),
            Self::Temple => (TEMPLE_CONSUME_TICK, TEMPLE_PASSABLE_TICK),
            // The moving approach to the separate Depths lock.
            Self::Depths => (73, 123),
        }
    }
}

#[derive(Clone, Debug)]
struct Opening {
    key: Option<KeyId>,
    elapsed: u8,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct KeyId {
    room: String,
    id: i32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct KeyInventory {
    held: Vec<KeyId>,
    used: BTreeSet<KeyId>,
    opened: BTreeMap<String, BTreeSet<i32>>,
}

#[derive(Clone, Debug)]
pub(crate) struct RoomLock {
    id: i32,
    pub solid: SolidRect,
    timing: LockTiming,
    start: Option<Opening>,
    pub open: bool,
}

impl RoomLock {
    pub fn center(&self) -> [i32; 2] {
        [self.solid.left + 16, self.solid.top + 16]
    }

    pub fn is_opening(&self) -> bool {
        self.start.is_some()
    }

    pub fn begin(&mut self, inventory: &KeyInventory, player: SolidRect) -> bool {
        if self.open || self.is_opening() {
            return false;
        }
        let Some(key) = inventory.held.first() else {
            return false;
        };
        let [x, y] = self.center();
        let dx = i64::from(x.clamp(player.left, player.right)) - i64::from(x);
        let dy = i64::from(y.clamp(player.top, player.bottom)) - i64::from(y);
        if dx.unsigned_abs() > 60 || dy.unsigned_abs() > 60 || dx * dx + dy * dy >= 3600 {
            return false;
        }
        self.start = Some(Opening {
            key: Some(key.clone()),
            elapsed: 0,
        });
        true
    }

    pub fn interrupt(&mut self) {
        self.start = None;
    }

    pub fn step(&mut self, inventory: &mut KeyInventory, room: &str) {
        let Some(start) = &mut self.start else {
            return;
        };
        start.elapsed += 1;
        let (consume, passable) = self.timing.ticks();
        if start.elapsed == consume {
            if let Some(key) = start.key.take() {
                inventory.held.retain(|held| *held != key);
                inventory.used.insert(key);
                inventory
                    .opened
                    .entry(room.to_owned())
                    .or_default()
                    .insert(self.id);
            }
        }
        if start.elapsed == passable {
            self.start = None;
            self.open = true;
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct RoomKey {
    id: i32,
    pub hitbox: SolidRect,
    pub taken: bool,
}

impl RoomKey {
    pub fn observe(&mut self, inventory: &mut KeyInventory, room: &str, player: SolidRect) {
        if self.taken
            || !self
                .hitbox
                .overlaps(player.left, player.top, player.right, player.bottom)
        {
            return;
        }
        self.taken = true;
        inventory.held.push(KeyId {
            room: room.to_owned(),
            id: self.id,
        });
    }
}

impl KeyInventory {
    pub fn count(&self) -> usize {
        self.held.len()
    }
}

pub(crate) fn load_locks(
    room: &Node<'_>,
    name: &str,
    inventory: &KeyInventory,
) -> Result<(Vec<RoomKey>, Vec<RoomLock>), TerrainError> {
    const BAD: TerrainError = TerrainError("invalid key or lock geometry");
    let entities = room
        .children
        .iter()
        .filter(|n| n.name == "entities")
        .flat_map(|group| &group.children);
    let mut keys = Vec::new();
    let mut locks = Vec::new();
    let mut ids = BTreeSet::new();
    for e in entities.filter(|n| matches!(n.name, "key" | "lockBlock")) {
        let id = coord(e, "id")
            .filter(|&v| v >= 0 && ids.insert(v))
            .ok_or(BAD)?;
        let x = coord(e, "x").ok_or(BAD)?;
        let y = coord(e, "y").ok_or(BAD)?;
        let rect = |x: i32, y: i32, size: i32| {
            Some(SolidRect {
                left: x,
                top: y,
                right: x.checked_add(size)?,
                bottom: y.checked_add(size)?,
            })
        };
        if e.name == "key" {
            let key = KeyId {
                room: name.to_owned(),
                id,
            };
            keys.push(RoomKey {
                id,
                hitbox: rect(
                    x.checked_sub(6).ok_or(BAD)?,
                    y.checked_sub(6).ok_or(BAD)?,
                    12,
                )
                .ok_or(BAD)?,
                taken: inventory.held.contains(&key) || inventory.used.contains(&key),
            });
        } else {
            locks.push(RoomLock {
                id,
                solid: rect(x, y, 32).ok_or(BAD)?,
                timing: LockTiming::Resort,
                start: None,
                open: inventory
                    .opened
                    .get(name)
                    .is_some_and(|ids| ids.contains(&id)),
            });
        }
        if keys.len() + locks.len() > 64 {
            return Err(BAD);
        }
    }
    Ok((keys, locks))
}

pub(crate) type RoomLockState = (KeyInventory, Vec<RoomKey>, Vec<RoomLock>);

pub(crate) fn temple_locks(
    room: &Node<'_>,
    name: &str,
    inventory: KeyInventory,
    collision: &mut RoomCollision,
) -> Result<RoomLockState, TerrainError> {
    let (keys, locks) = match name {
        "lvl_a-08" | "lvl_b-04" => (load_locks(room, name, &inventory)?.0, Vec::new()),
        "lvl_a-13" | "lvl_b-06" => {
            let (_, mut locks) = load_locks(room, name, &inventory)?;
            for lock in &mut locks {
                lock.timing = if name == "lvl_b-06" {
                    LockTiming::Depths
                } else {
                    LockTiming::Temple
                };
            }
            collision.lock_solids = locks
                .iter()
                .map(|lock| (!lock.open).then_some(lock.solid))
                .collect();
            (Vec::new(), locks)
        }
        _ => (Vec::new(), Vec::new()),
    };
    Ok((inventory, keys, locks))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opening_does_not_consume_a_key_until_the_gate_is_passable() {
        let mut inventory = KeyInventory::default();
        let mut key = RoomKey {
            id: 1,
            hitbox: SolidRect {
                left: 0,
                top: 0,
                right: 12,
                bottom: 12,
            },
            taken: false,
        };
        let mut door = RoomLock {
            id: 2,
            solid: SolidRect {
                left: 48,
                top: 0,
                right: 80,
                bottom: 32,
            },
            timing: LockTiming::Resort,
            start: None,
            open: false,
        };
        let near = SolidRect {
            left: 25,
            top: 14,
            right: 33,
            bottom: 25,
        };
        assert!(!door.begin(&inventory, near));
        key.observe(&mut inventory, "a", key.hitbox);
        key.observe(&mut inventory, "a", key.hitbox);
        assert_eq!(inventory.count(), 1);
        assert!(door.begin(&inventory, near));
        assert_eq!(inventory.count(), 1);
        door.interrupt();
        assert_eq!(inventory.count(), 1);
        assert!(door.begin(&inventory, near));
        for _ in 0..OPENING_TICKS - 1 {
            door.step(&mut inventory, "b");
            assert!(!door.open);
        }
        door.step(&mut inventory, "b");
        assert!(door.open);
        assert_eq!(inventory.count(), 0);
        assert!(inventory.opened["b"].contains(&2));
    }
}
