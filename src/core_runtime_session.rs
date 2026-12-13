use super::{RoomRun, SideExit};
use std::sync::Arc;

/// Caller-selected preview input, not a reading from the original or a save.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreviewAssists {
    Standard,
    Invincible,
}

impl PreviewAssists {
    pub fn parse(arg: &std::ffi::OsStr) -> Option<Self> {
        match arg.to_str()? {
            "standard" => Some(Self::Standard),
            "invincible" => Some(Self::Invincible),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Invincible => "invincible",
        }
    }
}

#[derive(Clone)]
pub struct Permit {
    session: Arc<()>,
    actor: u64,
    visit: u64,
}

impl Permit {
    fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.session, &other.session)
            && self.actor == other.actor
            && self.visit == other.visit
    }
}

enum Mount {
    Offered,
    Active { announced: bool },
}

pub(super) struct Binding {
    permit: Permit,
    mount: Mount,
}

/// Called only by the actual accepted lateral loader, after moving the exact
/// actor into its timed receiver. Position or room names cannot mint an offer.
pub(super) fn stage_handoff(old: &RoomRun, new: &mut RoomRun, side: SideExit) {
    let Some(source) = old.core_preview_session.as_ref() else {
        return;
    };
    if !matches!(source.mount, Mount::Active { .. })
        || new.core_preview_session.is_some()
        || !qualified_pair(old, new, side)
    {
        return;
    }
    new.core_preview_session = Some(Box::new(Binding {
        permit: source.permit.clone(),
        mount: Mount::Offered,
    }));
}

#[derive(Debug, Eq, PartialEq)]
pub struct Selection {
    pub assists: PreviewAssists,
    pub actor: u64,
    pub visit: u64,
}

/// Owns selection only. No protected-state, death, stats, queue, or save authority.
pub struct PreviewSession {
    key: Arc<()>,
    assists: PreviewAssists,
    next: u64,
}

impl PreviewSession {
    pub fn new(assists: PreviewAssists) -> Self {
        Self {
            key: Arc::new(()),
            assists,
            next: 1,
        }
    }

    fn reserve(&mut self, n: u64) -> Option<u64> {
        let start = self.next;
        self.next = start.checked_add(n)?;
        Some(start)
    }

    fn binding(&self, actor: u64, visit: u64) -> Binding {
        Binding {
            permit: Permit {
                session: Arc::clone(&self.key),
                actor,
                visit,
            },
            mount: Mount::Active { announced: false },
        }
    }

    pub fn enter(&mut self, room: &mut RoomRun) -> bool {
        if room.name != "lvl_00" || room.core_preview_session.is_some() {
            return false;
        }
        let Some(actor) = self.reserve(2) else {
            return false;
        };
        room.core_preview_session = Some(Box::new(self.binding(actor, actor + 1)));
        true
    }

    pub fn follow(&mut self, old: &mut RoomRun, new: &mut RoomRun, side: SideExit) -> bool {
        let Some(permit) = self.active_permit(old) else {
            return false;
        };
        if !qualified_pair(old, new, side)
            || !new.core_preview_session.as_ref().is_some_and(|offer| {
                matches!(offer.mount, Mount::Offered) && offer.permit.same(&permit)
            })
        {
            return false;
        }
        let Some(visit) = self.reserve(1) else {
            return false;
        };
        self.retire(old);
        new.core_preview_session = Some(Box::new(self.binding(permit.actor, visit)));
        true
    }

    pub fn retire(&self, room: &mut RoomRun) {
        if room
            .core_preview_session
            .as_ref()
            .is_some_and(|b| Arc::ptr_eq(&b.permit.session, &self.key))
        {
            room.core_preview_session = None;
        }
    }

    pub fn fresh_permit(&self, room: &RoomRun) -> Option<Permit> {
        // Sample before the step: the last timed update is still not an
        // ordinary gameplay update even if it clears the lock for next time.
        (room.horizontal_handoff.is_none())
            .then(|| self.active_permit(room))
            .flatten()
    }

    fn active_permit(&self, room: &RoomRun) -> Option<Permit> {
        let binding = room.core_preview_session.as_ref()?;
        (matches!(binding.mount, Mount::Active { .. })
            && Arc::ptr_eq(&binding.permit.session, &self.key))
        .then(|| binding.permit.clone())
    }

    pub fn admit_input(&self, room: &mut RoomRun, permit: Permit) -> Option<Selection> {
        let binding = room.core_preview_session.as_mut()?;
        if room.horizontal_handoff.is_some()
            || !matches!(binding.mount, Mount::Active { announced: false })
            || !Arc::ptr_eq(&binding.permit.session, &self.key)
            || !binding.permit.same(&permit)
        {
            return None;
        }
        binding.mount = Mount::Active { announced: true };
        Some(Selection {
            assists: self.assists,
            actor: permit.actor,
            visit: permit.visit,
        })
    }
}

fn qualified_pair(old: &RoomRun, new: &RoomRun, side: SideExit) -> bool {
    matches!(
        (old.name.as_str(), new.name.as_str(), side),
        ("lvl_00", "lvl_01", SideExit::Right) | ("lvl_01", "lvl_02", SideExit::Right)
    ) && old.ended
        && old.side_exit() == Some(side)
        && old
            .side_neighbor(side)
            .is_some_and(|(name, bounds)| *name == new.name && *bounds == new.bounds)
        && new.horizontal_handoff.is_some_and(|step| {
            step.remaining == 40 && step.target_y == old.actor.vertical.axis.position()
        })
        && same_actor_snapshot(&old.actor, &new.actor)
}

fn same_actor_snapshot(
    a: &crate::locomotion::NormalLocomotion,
    b: &crate::locomotion::NormalLocomotion,
) -> bool {
    let same_axis = |x: crate::movement::PixelAxis, y: crate::movement::PixelAxis| {
        x.position() == y.position() && x.remainder().to_bits() == y.remainder().to_bits()
    };
    same_axis(a.horizontal, b.horizontal)
        && same_axis(a.vertical.axis, b.vertical.axis)
        && a.horizontal_speed.to_bits() == b.horizontal_speed.to_bits()
        && a.vertical.speed.to_bits() == b.vertical.speed.to_bits()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        locomotion::NormalLocomotion,
        map::{Map, Node, Value},
        movement::PixelAxis,
        vertical::NormalVertical,
    };

    fn test_map() -> Map<'static> {
        Map {
            name: "session-fixture",
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: ["lvl_00", "lvl_01", "lvl_02"]
                        .iter()
                        .enumerate()
                        .map(|(i, name)| Node {
                            name: "level",
                            attributes: vec![
                                ("name", Value::Text((*name).into())),
                                ("x", Value::Int(i as i32 * 32)),
                                ("y", Value::Int(0)),
                                ("width", Value::Int(32)),
                                ("height", Value::Int(32)),
                            ],
                            children: vec![Node {
                                name: "solids",
                                attributes: vec![(
                                    "innerText",
                                    Value::Text("0000\n0000\n0000\n1111".into()),
                                )],
                                children: vec![],
                            }],
                        })
                        .collect(),
                }],
            },
        }
    }

    fn room(name: &'static str) -> RoomRun {
        let map = test_map();
        let xpos = ["lvl_00", "lvl_01", "lvl_02"]
            .iter()
            .position(|n| *n == name)
            .unwrap() as i32;
        let actor = NormalLocomotion {
            horizontal: PixelAxis::new(xpos * 32 + 16),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(24), 0.0),
        };
        RoomRun::load(&map, name, actor).unwrap()
    }

    fn timed(source: &mut RoomRun) -> RoomRun {
        source.enable_ordinary_dash();
        source.enable_timed_side_handoffs();
        source.ended = true; // Synthetic precondition; the SDL test must earn its own seam.
        source.actor.horizontal = PixelAxis::new(source.bounds.right - 2);
        source
            .enter_side_room(&test_map(), SideExit::Right)
            .unwrap()
    }

    #[test]
    fn only_a_current_explicit_multi_room_owner_and_fresh_actor_are_admitted() {
        let mut a = PreviewSession::new(PreviewAssists::Standard);
        let mut b = PreviewSession::new(PreviewAssists::Invincible);
        let mut old = room("lvl_00");
        let mut other = room("lvl_00");
        let mut first = room("lvl_01");
        let mut second = room("lvl_02");
        assert!(a.fresh_permit(&old).is_none());
        assert!(!a.enter(&mut first));
        assert!(a.enter(&mut old));
        assert!(b.enter(&mut other));
        assert!(!a.enter(&mut old));
        let boot = a.fresh_permit(&old).unwrap();
        let foreign = b.fresh_permit(&other).unwrap();
        assert_eq!((boot.actor, boot.visit), (foreign.actor, foreign.visit));
        assert_eq!(a.admit_input(&mut old, foreign), None);
        assert!(b.fresh_permit(&old).is_none());
        b.retire(&mut old);
        assert_eq!(
            a.admit_input(&mut old, boot.clone()),
            Some(Selection {
                assists: PreviewAssists::Standard,
                actor: 1,
                visit: 2,
            })
        );
        assert_eq!(a.admit_input(&mut old, boot.clone()), None);
        assert!(!a.follow(&mut old, &mut first, SideExit::Left));
        assert!(!a.follow(&mut old, &mut second, SideExit::Right));
        assert!(!a.follow(&mut old, &mut first, SideExit::Right));
        let mut first = timed(&mut old);
        let mut same_pose_foreign_offer = timed(&mut other);
        assert!(same_actor_snapshot(
            &first.actor,
            &same_pose_foreign_offer.actor
        ));
        assert!(a.fresh_permit(&first).is_none());
        assert!(b.fresh_permit(&same_pose_foreign_offer).is_none());
        assert!(!a.follow(&mut old, &mut same_pose_foreign_offer, SideExit::Right));
        assert!(a.fresh_permit(&old).is_some());
        b.retire(&mut same_pose_foreign_offer);
        assert!(same_pose_foreign_offer.core_preview_session.is_none());
        let x = first.actor.horizontal;
        first.actor.horizontal = PixelAxis::new(x.position() + 1);
        assert!(!a.follow(&mut old, &mut first, SideExit::Right));
        first.actor.horizontal = x;
        assert!(a.follow(&mut old, &mut first, SideExit::Right));
        assert!(a.fresh_permit(&old).is_none());
        assert_eq!(a.admit_input(&mut first, boot.clone()), None);
        assert!(a.fresh_permit(&first).is_none());
        let carried = a.active_permit(&first).unwrap();
        assert_eq!((carried.actor, carried.visit), (1, 3));
        assert_eq!(a.admit_input(&mut first, carried.clone()), None);
        first.horizontal_handoff = None; // Synthetic step completion.
        let mut second = timed(&mut first);
        assert!(a.follow(&mut first, &mut second, SideExit::Right));
        assert_eq!(a.admit_input(&mut second, carried), None);
        assert!(a.fresh_permit(&second).is_none());
        let prior = a.active_permit(&second).unwrap();
        assert_eq!((prior.actor, prior.visit), (1, 4));
        a.retire(&mut second);
        assert!(a.enter(&mut old));
        assert_eq!(a.admit_input(&mut old, prior), None);
        let current = a.fresh_permit(&old).unwrap();
        assert_eq!(
            a.admit_input(&mut old, current),
            Some(Selection {
                assists: PreviewAssists::Standard,
                actor: 5,
                visit: 6,
            })
        );
    }

    #[test]
    fn overflow_and_unsupported_policy_do_not_mint_an_owner() {
        let arg = std::ffi::OsStr::new("unknown");
        assert_eq!(PreviewAssists::parse(arg), None);
        let mut a = PreviewSession::new(PreviewAssists::Invincible);
        let mut r = room("lvl_00");
        a.next = u64::MAX - 1;
        assert!(!a.enter(&mut r));
        assert!(a.fresh_permit(&r).is_none());
        assert_eq!(a.next, u64::MAX - 1);
    }
}
