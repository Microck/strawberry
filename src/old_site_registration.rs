//! View-local, typed receipt from an ordinary Old Site A Dash.

use super::*;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct RunSeal(Arc<()>);
/// Opaque identity for one selected-profile Old Site viewport.
#[derive(Debug)]
pub struct Earned(RunSeal);
impl Earned {
    pub fn belongs_to(&self, run: &RunSeal) -> bool {
        Arc::ptr_eq(&self.0 .0, &run.0)
    }
}
impl RunSeal {
    pub fn fresh() -> Self {
        Self(Arc::new(()))
    }
}
impl Default for RunSeal {
    fn default() -> Self {
        Self::fresh()
    }
}
#[derive(Clone, Debug)]
struct Ticket {
    run: RunSeal,
    visit: Arc<()>,
    id: i32,
}
#[derive(Debug)]
pub(super) struct Producer {
    ticket: Ticket,
    gem: [i32; 4],
    receipt: bool,
    attempted: bool,
    pending: Option<Ticket>,
}
impl Producer {
    fn accepts(&self, t: &Ticket) -> bool {
        t.id == self.ticket.id
            && Arc::ptr_eq(&t.run.0, &self.ticket.run.0)
            && Arc::ptr_eq(&t.visit, &self.ticket.visit)
    }
    fn commit(&mut self, ticket: &Ticket) -> bool {
        if self.receipt || !self.accepts(ticket) {
            return false;
        }
        self.receipt = true;
        true
    }
    fn touches(&self, [x, y]: [i32; 2]) -> bool {
        let [l, t, r, b] = self.gem.map(i64::from);
        let x = i64::from(x);
        let y = i64::from(y);
        x - 4 < r && x + 4 > l && y - 11 < b && y - 2 > t
    }
    pub(super) fn observe(&mut self, before: [i32; 2], after: [i32; 2]) {
        if before == after || !self.touches(after) || self.attempted {
            return;
        }
        self.attempted = true;
        self.pending = Some(self.ticket.clone());
    }
}
fn single<'n, T>(mut rows: impl Iterator<Item = &'n T>) -> Option<&'n T> {
    let v = rows.next()?;
    rows.next().is_none().then_some(v)
}
fn unique_gem_id(list: &Node<'_>, gem: &Node<'_>) -> Option<i32> {
    let id = coord(gem, "id").filter(|id| *id >= 0)?;
    for other in list
        .children
        .iter()
        .filter(|other| !std::ptr::eq(*other, gem))
    {
        if other
            .attributes
            .iter()
            .filter(|(key, _)| *key == "id")
            .count()
            > 1
            || coord(other, "id") == Some(id)
        {
            return None;
        }
    }
    Some(id)
}

impl RoomRun {
    pub fn attach_old_site_registration(
        &mut self,
        map: &Map<'_>,
        actor: &RunSeal,
    ) -> Result<(), TerrainError> {
        const BAD: TerrainError = TerrainError("unqualified Old Site registration receiver");
        if map.name != "2-OldSite"
            || self.name != "lvl_s2"
            || self.up_handoff.is_none()
            || self.lifecycle_enabled
            || !self.has_ordinary_dash()
            || self.old_site_registration.is_some()
        {
            return Err(BAD);
        }
        let level = Self::find_room(map, "lvl_s2")?;
        if room_bounds(level)? != self.bounds {
            return Err(BAD);
        }
        let entities = single(level.children.iter().filter(|n| n.name == "entities")).ok_or(BAD)?;
        let gem = single(entities.children.iter().filter(|n| n.name == "blackGem")).ok_or(BAD)?;
        if !gem.children.is_empty()
            || gem.attributes.iter().filter(|(k, _)| *k == "fake").count() > 1
            || gem
                .attributes
                .iter()
                .any(|(k, v)| *k == "fake" && !matches!(v, Value::Bool(false)))
        {
            return Err(BAD);
        }
        for name in ["x", "y", "id"] {
            if gem.attributes.iter().filter(|(k, _)| *k == name).count() != 1 {
                return Err(BAD);
            }
        }
        let id = unique_gem_id(entities, gem).ok_or(BAD)?;
        let x = coord(gem, "x")
            .and_then(|i| self.bounds.left.checked_add(i))
            .ok_or(BAD)?;
        let y = coord(gem, "y")
            .and_then(|i| self.bounds.top.checked_add(i))
            .ok_or(BAD)?;
        let g = [
            x.checked_sub(8),
            y.checked_sub(8),
            x.checked_add(8),
            y.checked_add(8),
        ];
        let [Some(l), Some(t), Some(r), Some(b)] = g else {
            return Err(BAD);
        };
        if l < self.bounds.left
            || t < self.bounds.top
            || r > self.bounds.right
            || b > self.bounds.bottom
        {
            return Err(BAD);
        }
        self.old_site_registration = Some(Producer {
            ticket: Ticket {
                run: actor.clone(),
                visit: Arc::new(()),
                id,
            },
            gem: [l, t, r, b],
            receipt: false,
            attempted: false,
            pending: None,
        });
        Ok(())
    }
    /// Marker bounds for the current unearned, qualified visit only.
    pub fn old_site_registration_bounds(&self) -> Option<[i32; 4]> {
        self.old_site_registration
            .as_ref()
            .filter(|producer| !producer.receipt)
            .map(|producer| producer.gem)
    }

    pub fn finish_old_site_registration(&mut self, actor: &RunSeal) -> Option<Earned> {
        let p = self.old_site_registration.as_mut()?;
        let t = p.pending.take()?;
        if !Arc::ptr_eq(&t.run.0, &actor.0) || !p.commit(&t) {
            return None;
        }
        Some(Earned(t.run))
    }

    pub fn retire_old_site_registration(&mut self) -> bool {
        self.old_site_registration.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registration_refuses_any_ambiguous_sibling_id() {
        let entity = |name, ids: &[i32]| Node {
            name,
            attributes: ids.iter().map(|id| ("id", Value::Int(*id))).collect(),
            children: Vec::new(),
        };
        for (sibling_ids, expected) in [
            (&[][..], Some(7)),
            (&[8][..], Some(7)),
            (&[7][..], None),
            (&[8, 7][..], None),
            (&[8, 9][..], None),
        ] {
            let list = Node {
                name: "entities",
                attributes: Vec::new(),
                children: vec![entity("blackGem", &[7]), entity("decor", sibling_ids)],
            };
            assert_eq!(unique_gem_id(&list, &list.children[0]), expected);
        }
    }

    #[test]
    fn seal_rejects_duplicate_wrong_visit_wrong_actor_wrong_gem_and_stale() {
        let a = RunSeal::fresh();
        let visit = Arc::new(());
        let ticket = Ticket {
            run: a.clone(),
            visit: visit.clone(),
            id: 7,
        };
        let producer = || Producer {
            ticket: ticket.clone(),
            gem: [8, 8, 24, 24],
            receipt: false,
            attempted: false,
            pending: None,
        };
        let mut p = producer();
        assert!(p.touches([12, 18]));
        assert!(!p.touches([4, 18]));
        for t in [
            Ticket {
                run: RunSeal::fresh(),
                ..ticket.clone()
            },
            Ticket {
                visit: Arc::new(()),
                ..ticket.clone()
            },
            Ticket {
                id: 8,
                ..ticket.clone()
            },
        ] {
            assert!(!p.commit(&t));
        }
        p.observe([4, 18], [12, 18]);
        assert!(!p.receipt && p.pending.is_some());
        // Retiring a pending transaction does not produce a registration.
        let abandoned = p.pending.take().unwrap();
        let mut next = producer();
        next.ticket.visit = Arc::new(());
        assert!(!next.commit(&abandoned));
        assert!(p.commit(&ticket));
        assert!(!p.commit(&ticket));
    }
}
