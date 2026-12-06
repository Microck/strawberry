//! Repeatable one-dash pickups in the stationary-room preview.

use crate::{
    locomotion::NormalLocomotion,
    map::{Node, Value},
    room_collision::coord,
    room_run::REFERENCE_DT,
    terrain::TerrainError,
};

#[derive(Clone, Copy, Debug)]
pub(crate) struct DashRefill {
    center: [i32; 2],
    remaining: f32,
}

impl DashRefill {
    pub(crate) fn load_pickups(room: &Node<'_>) -> Result<Vec<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid repeatable dash refill");
        let mut pickups = Vec::new();
        for n in room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|n| &n.children)
            .filter(|n| n.name == "refill")
        {
            let flag = |name| match n.attributes.iter().find(|(k, _)| *k == name) {
                None => Ok(false),
                Some((_, Value::Bool(v))) => Ok(*v),
                _ => Err(BAD),
            };
            if flag("twoDash")? || flag("oneUse")? {
                continue;
            }
            let axis = |key| {
                coord(room, key)
                    .zip(coord(n, key))
                    .and_then(|(origin, offset)| origin.checked_add(offset))
                    .ok_or(BAD)
            };
            pickups.push(Self {
                center: [axis("x")?, axis("y")?],
                remaining: 0.0,
            });
        }
        Ok(pickups)
    }

    pub(crate) fn marker(self) -> Option<[i64; 4]> {
        self.ready().then(|| {
            let [x, y] = self.center.map(i64::from);
            [x - 5, y - 5, x + 5, y + 5]
        })
    }

    pub(crate) fn touch(self, actor: NormalLocomotion, crouched: bool) -> bool {
        let [x, y] = self.center.map(i64::from);
        let px = i64::from(actor.horizontal.position());
        let py = i64::from(actor.vertical.axis.position());
        self.ready()
            && px + 4 > x - 8
            && px - 4 < x + 8
            && py > y - 8
            && py - if crouched { 6 } else { 11 } < y + 8
    }

    pub(crate) fn take(&mut self) {
        self.remaining = 2.5;
    }

    pub(crate) fn advance(&mut self) {
        self.remaining = (self.remaining - REFERENCE_DT).max(0.0);
    }

    fn ready(self) -> bool {
        self.remaining == 0.0
    }
}
