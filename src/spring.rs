//! Upward, player-usable stationary springs.

use crate::{
    locomotion::NormalLocomotion,
    map::{Node, Value},
    room_collision::coord,
    terrain::TerrainError,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FloorSpring {
    x: i32,
    pub(crate) top: i32,
}

impl FloorSpring {
    pub(crate) fn from_room(room: &Node<'_>) -> Result<Vec<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid floor spring");
        let mut springs = Vec::new();
        for entity in room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|n| &n.children)
            .filter(|node| node.name == "spring")
        {
            match entity.attributes.iter().find(|(k, _)| *k == "playerCanUse") {
                Some((_, Value::Bool(false))) => continue,
                Some((_, Value::Bool(true))) | None => {}
                _ => return Err(BAD),
            }
            let x = coord(room, "x")
                .zip(coord(entity, "x"))
                .and_then(|(origin, offset)| origin.checked_add(offset))
                .ok_or(BAD)?;
            let top = coord(room, "y")
                .zip(coord(entity, "y"))
                .and_then(|(origin, offset)| origin.checked_add(offset))
                .and_then(|y| y.checked_sub(6))
                .ok_or(BAD)?;
            springs.push(Self { x, top });
        }
        Ok(springs)
    }

    pub(crate) fn rectangle(self) -> [i64; 4] {
        let x = i64::from(self.x);
        let y = i64::from(self.top);
        [x - 8, y, x + 8, y + 6]
    }

    pub(crate) fn catches(self, actor: NormalLocomotion, crouched: bool) -> bool {
        let x = i64::from(actor.horizontal.position());
        let y = i64::from(actor.vertical.axis.position());
        let [left, top, right, bottom] = self.rectangle();
        actor.vertical.speed >= 0.0
            && x + 4 > left
            && x - 4 < right
            && y - 2 > top
            && y - if crouched { 6 } else { 11 } < bottom
    }
}
