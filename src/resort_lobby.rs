//! Preview state for the resort's first talk interaction and ghost door.

use crate::{
    map::{Node, Value},
    room_collision::{coord, SolidRect},
    story::{ScriptedWalk, WalkTarget},
    terrain::TerrainError,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LobbyPhase {
    Exploring,
    Introduction,
    Dialogue,
    Leaving,
    Open,
}

#[derive(Clone, Copy, Debug)]
pub struct LobbyVisual {
    pub npc: Option<[i32; 2]>,
    pub door: Option<[i32; 2]>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Lobby {
    pub npc: [i32; 2],
    pub door: SolidRect,
    world_origin: [i32; 2],
    pub phase: LobbyPhase,
    age: u16,
    first_walk: Option<ScriptedWalk>,
    backed_up: bool,
    zoomed_out: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Hallway {
    npc: [i32; 2],
    pub index: u8,
    pub phase: LobbyPhase,
    age: u16,
}

impl Hallway {
    pub fn from_room(
        room: &Node<'_>,
        origin: [i32; 2],
        completed: u8,
    ) -> Result<Option<Self>, TerrainError> {
        let Some((npc, index)) = room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|group| &group.children)
            .filter(|n| n.name == "npc")
            .find_map(|n| {
                n.attributes.iter().find_map(|(k, v)| match (k, v) {
                    (&"npc", Value::Text(tag)) if tag == "oshiro_03_hallway" => Some((n, 0)),
                    (&"npc", Value::Text(tag)) if tag == "oshiro_03_hallway2" => Some((n, 1)),
                    _ => None,
                })
            })
        else {
            return Ok(None);
        };
        let [Some(x), Some(y)] = ["x", "y"].map(|k| coord(npc, k)) else {
            return Err(TerrainError("invalid Oshiro hallway location"));
        };
        Ok(Some(Self {
            npc: [x.saturating_add(origin[0]), y.saturating_add(origin[1])],
            index,
            phase: if completed & (1 << index) != 0 {
                LobbyPhase::Open
            } else {
                LobbyPhase::Exploring
            },
            age: 0,
        }))
    }

    pub fn observe(&mut self, x: i32) {
        match self.phase {
            LobbyPhase::Exploring if x > self.npc[0].saturating_sub(60) => {
                self.phase = LobbyPhase::Introduction;
                self.age = 0;
            }
            LobbyPhase::Introduction => {
                self.age = self.age.saturating_add(1);
                if self.age == 2 {
                    self.phase = LobbyPhase::Dialogue;
                }
            }
            _ => {}
        }
    }

    pub fn controls_locked(self) -> bool {
        matches!(self.phase, LobbyPhase::Dialogue | LobbyPhase::Leaving)
    }

    pub fn finish(&mut self) -> bool {
        if self.phase != LobbyPhase::Dialogue {
            return false;
        }
        self.phase = LobbyPhase::Leaving;
        self.age = 0;
        true
    }

    pub fn advance(&mut self) {
        if self.phase == LobbyPhase::Leaving {
            self.age = self.age.saturating_add(1);
            if self.age == 60 {
                self.phase = LobbyPhase::Open;
            }
        }
    }

    pub fn npc_position(self) -> Option<[i32; 2]> {
        let [x, y] = self.npc;
        (self.phase != LobbyPhase::Open).then(|| {
            [
                if self.phase == LobbyPhase::Leaving {
                    x.saturating_add(i32::from(self.age) * 2)
                } else {
                    x
                },
                y,
            ]
        })
    }
}

#[cfg(test)]
mod hallway_tests {
    use super::*;

    #[test]
    fn hallway_locks_only_after_approach_and_releases_after_exit() {
        let mut hall = Hallway {
            npc: [200, 40],
            index: 0,
            phase: LobbyPhase::Exploring,
            age: 0,
        };
        hall.observe(140);
        assert_eq!(hall.phase, LobbyPhase::Exploring);
        hall.observe(141);
        assert_eq!(hall.phase, LobbyPhase::Introduction);
        assert!(!hall.controls_locked());
        hall.observe(142);
        assert!(!hall.controls_locked());
        hall.observe(143);
        assert!(hall.controls_locked());
        assert!(hall.finish());
        for _ in 0..59 {
            hall.advance();
            assert!(hall.controls_locked());
        }
        hall.advance();
        assert!(!hall.controls_locked());
        assert_eq!(hall.npc_position(), None);
        hall.observe(250);
        assert_eq!(hall.phase, LobbyPhase::Open);
    }
}

impl Lobby {
    pub fn from_room(
        room: &Node<'_>,
        origin: [i32; 2],
        completed: bool,
    ) -> Result<Option<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid resort lobby geometry");
        let entities = || {
            room.children
                .iter()
                .filter(|n| n.name == "entities")
                .flat_map(|group| &group.children)
        };
        let mut npc = entities().filter(|n| {
            n.name == "npc"
                && n.attributes.iter().any(|(k, v)| {
                    *k == "npc" && matches!(v,Value::Text(tag) if tag=="oshiro_03_lobby")
                })
        });
        let mut doors = entities().filter(|n| n.name == "oshirodoor");
        let (npc, door) = match (npc.next(), doors.next()) {
            (None, None) => return Ok(None),
            (Some(n), Some(d)) if npc.next().is_none() && doors.next().is_none() => (n, d),
            _ => return Err(BAD),
        };
        let x = coord(npc, "x")
            .and_then(|x| x.checked_add(origin[0]))
            .ok_or(BAD)?;
        let y = coord(npc, "y")
            .and_then(|y| y.checked_add(origin[1]))
            .ok_or(BAD)?;
        let left = coord(door, "x").ok_or(BAD)?;
        let top = coord(door, "y").ok_or(BAD)?;
        Ok(Some(Self {
            npc: [x, y],
            door: SolidRect {
                left,
                top,
                right: left.checked_add(32).ok_or(BAD)?,
                bottom: top.checked_add(32).ok_or(BAD)?,
            },
            world_origin: origin,
            phase: if completed {
                LobbyPhase::Open
            } else {
                LobbyPhase::Exploring
            },
            age: 0,
            first_walk: None,
            backed_up: false,
            zoomed_out: false,
        }))
    }

    pub fn door_center(self) -> [i32; 2] {
        [
            self.world_origin[0]
                .saturating_add(self.door.left)
                .saturating_add(16),
            self.world_origin[1]
                .saturating_add(self.door.top)
                .saturating_add(16),
        ]
    }

    pub fn can_talk(self, actor: SolidRect) -> bool {
        let [x, y] = self.npc;
        self.phase == LobbyPhase::Exploring
            && actor.left < x.saturating_add(12)
            && actor.right > x.saturating_sub(30)
            && actor.top < y.saturating_add(16)
            && actor.bottom > y.saturating_sub(16)
    }

    pub fn talk(&mut self, actor: SolidRect, from: i32) -> bool {
        if !self.can_talk(actor) {
            return false;
        }
        self.phase = LobbyPhase::Introduction;
        self.first_walk = Some(ScriptedWalk::new(
            WalkTarget::Near(self.npc[0].saturating_sub(16)),
            from,
        ));
        true
    }

    pub fn controls_locked(self) -> bool {
        matches!(
            self.phase,
            LobbyPhase::Introduction | LobbyPhase::Dialogue | LobbyPhase::Leaving
        )
    }

    pub fn step(&mut self, x: i32) -> Option<ScriptedWalk> {
        self.age = self.age.saturating_add(1);
        match self.phase {
            LobbyPhase::Introduction => {
                if self.age >= 241 && !self.backed_up {
                    self.backed_up = true;
                    self.first_walk = Some(ScriptedWalk::new(
                        WalkTarget::Exact(x.saturating_sub(12)),
                        x,
                    ));
                }
                if self.age >= 455 {
                    self.phase = LobbyPhase::Dialogue;
                }
            }
            LobbyPhase::Leaving if self.age >= 100 => self.phase = LobbyPhase::Open,
            _ => (),
        }
        self.first_walk
    }

    pub fn stop_walk(&mut self) {
        self.first_walk = None;
    }

    pub fn cue(&mut self, id: u16) -> Option<u16> {
        if self.phase != LobbyPhase::Dialogue || id != 0 || self.zoomed_out {
            return None;
        }
        self.zoomed_out = true;
        Some(30)
    }

    pub fn finish(&mut self) -> bool {
        if self.phase != LobbyPhase::Dialogue || !self.zoomed_out {
            return false;
        }
        self.phase = LobbyPhase::Leaving;
        self.age = 0;
        true
    }

    pub fn solid(self) -> Option<SolidRect> {
        (self.phase != LobbyPhase::Open).then_some(self.door)
    }

    pub fn npc_position(self) -> Option<[i32; 2]> {
        if self.phase == LobbyPhase::Open {
            return None;
        }
        let [x, y] = self.npc;
        let y = if self.phase == LobbyPhase::Introduction && (134..408).contains(&self.age) {
            y.saturating_sub(16)
        } else {
            y
        };
        let x = if self.phase == LobbyPhase::Leaving {
            x.saturating_add(i32::from(self.age) * 2)
        } else {
            x
        };
        Some([x, y])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_completed_talk_opens_the_door() {
        let door = SolidRect {
            left: 100,
            top: 0,
            right: 132,
            bottom: 32,
        };
        let mut lobby = Lobby {
            npc: [50, 36],
            door,
            world_origin: [0, 0],
            phase: LobbyPhase::Exploring,
            age: 0,
            first_walk: None,
            backed_up: false,
            zoomed_out: false,
        };
        assert_eq!(lobby.solid(), Some(door));
        assert!(!lobby.talk(
            SolidRect {
                left: -12,
                top: 32,
                right: -4,
                bottom: 43
            },
            -8
        ));
        assert!(lobby.talk(
            SolidRect {
                left: 38,
                top: 25,
                right: 46,
                bottom: 36
            },
            42
        ));
        assert!(lobby.controls_locked());
        assert!(!lobby.finish());
        for _ in 0..455 {
            if lobby.step(42).is_some() {
                lobby.stop_walk();
            }
        }
        assert_eq!(lobby.phase, LobbyPhase::Dialogue);
        assert!(lobby.cue(1).is_none());
        assert_eq!(lobby.cue(0), Some(30));
        assert!(lobby.cue(0).is_none());
        assert!(lobby.finish());
        for _ in 0..99 {
            lobby.step(42);
        }
        assert_eq!(lobby.solid(), Some(door));
        lobby.step(42);
        assert!(!lobby.controls_locked());
        assert_eq!(lobby.solid(), None);
    }
}

/// The suite's control lock, approach and ceiling release. Dialogue art and
/// other cutscene effects are handled separately from the durable room state.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Suite {
    pub npc: [i32; 2],
    pub block_id: i32,
    delay: u8,
    walked: bool,
    cues: usize,
}

impl Suite {
    pub fn from_room(room: &Node<'_>, origin: [i32; 2]) -> Result<Option<Self>, TerrainError> {
        use crate::room_collision::DashBlock;
        let entities = room
            .children
            .iter()
            .filter(|node| node.name == "entities")
            .flat_map(|group| &group.children);
        let Some(npc) = entities.clone().find(|node| {
            node.name == "npc"
                && node.attributes.iter().any(|(key, value)| {
                    *key == "npc" && matches!(value, Value::Text(tag) if tag == "oshiro_03_suite")
                })
        }) else {
            return Ok(None);
        };
        const BAD: TerrainError = TerrainError("invalid Resort suite setup");
        let [Some(x), Some(y)] = ["x", "y"].map(|key| coord(npc, key)) else {
            return Err(BAD);
        };
        let blocks = DashBlock::read_room_blocks(room)?;
        let [block] = blocks.as_slice() else {
            return Err(BAD);
        };
        let x = x.checked_add(origin[0]).ok_or(BAD)?;
        x.checked_add(32).ok_or(BAD)?;
        Ok(Some(Self {
            npc: [x, y.checked_add(origin[1]).ok_or(BAD)?],
            block_id: block.persistent_id.ok_or(BAD)?,
            delay: 24,
            walked: false,
            cues: 0,
        }))
    }

    pub fn approach(&mut self, player_x: i32) -> Option<ScriptedWalk> {
        if self.delay > 0 {
            self.delay -= 1;
            return None;
        }
        (!self.walked).then(|| ScriptedWalk::new(WalkTarget::Near(self.npc[0] + 32), player_x))
    }

    pub fn finish_approach(&mut self) {
        self.walked = true;
    }

    pub fn dialogue(self) -> bool {
        self.walked
    }

    pub fn cue(&mut self, id: u16) -> bool {
        if !self.dialogue() || [3, 0, 1, 6, 4, 5, 2].get(self.cues) != Some(&id) {
            return false;
        }
        self.cues += 1;
        true
    }

    pub fn can_finish(self) -> bool {
        self.cues == 7
    }
}
