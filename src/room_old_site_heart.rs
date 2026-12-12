//! Ordinary contact and cue ownership for the standalone Old Site A preview.
use std::sync::Arc;

use super::{room_bounds, room_name, Bounds, Map, Node, RoomRun, TerrainError, Value};

const BAD: TerrainError = TerrainError("invalid Old Site A cue marker");

/// Opaque registration acknowledgement bound to one live room attachment.
pub struct OldSiteCueTicket(Arc<()>);

#[derive(Clone, Copy, Eq, PartialEq)]
enum PresentationState {
    Ready,
    AwaitingDisplay,
    Displayed,
    Finished,
}

pub(super) struct ContactProbe {
    bounds: Bounds,
    state: PresentationState,
    instance: Arc<()>,
}

fn unique<T>(mut values: impl Iterator<Item = T>) -> Result<T, TerrainError> {
    let value = values.next().ok_or(BAD)?;
    if values.next().is_some() {
        return Err(BAD);
    }
    Ok(value)
}

fn field<'a, 'b>(node: &'a Node<'b>, name: &str) -> Result<Option<&'a Value<'b>>, TerrainError> {
    let mut fields = node.attributes.iter().filter(|(k, _)| *k == name);
    let value = fields.next().map(|(_, v)| v);
    if fields.next().is_some() {
        return Err(BAD);
    }
    Ok(value)
}

fn as_integer(value: Option<&Value<'_>>) -> Option<i32> {
    match value? {
        Value::Byte(n) => Some(i32::from(*n)),
        Value::Short(n) => Some(i32::from(*n)),
        Value::Int(n) => Some(*n),
        _ => None,
    }
}

impl ContactProbe {
    fn attach(map: &Map<'_>, run: &RoomRun) -> Result<Self, TerrainError> {
        if map.name != "2-OldSite"
            || run.name != "lvl_s2"
            || run.lifecycle_enabled
            || !run.has_ordinary_dash()
            || run.old_site_heart_cue.is_some()
        {
            return Err(BAD);
        }
        let levels = unique(map.root.children.iter().filter(|n| n.name == "levels"))?;
        let level = unique(
            levels
                .children
                .iter()
                .filter(|n| n.name == "level" && room_name(n) == Ok("lvl_s2")),
        )?;
        if room_bounds(level)? != run.bounds
            || !matches!(field(level, "name")?, Some(Value::Text(s)) if s == "lvl_s2")
        {
            return Err(BAD);
        }
        let list = unique(level.children.iter().filter(|n| n.name == "entities"))?;
        let gem = unique(list.children.iter().filter(|n| n.name == "blackGem"))?;
        if !matches!(field(gem, "fake")?, None | Some(Value::Bool(false)))
            || !gem.children.is_empty()
        {
            return Err(BAD);
        }
        let id = as_integer(field(gem, "id")?)
            .filter(|id| *id >= 0)
            .ok_or(BAD)?;
        for other in list
            .children
            .iter()
            .filter(|other| !std::ptr::eq(*other, gem))
        {
            if as_integer(field(other, "id")?) == Some(id) {
                return Err(BAD);
            }
        }
        let x = as_integer(field(gem, "x")?)
            .and_then(|x| run.bounds.left.checked_add(x))
            .ok_or(BAD)?;
        let y = as_integer(field(gem, "y")?)
            .and_then(|y| run.bounds.top.checked_add(y))
            .ok_or(BAD)?;
        let bounds = Bounds {
            left: x.checked_sub(8).ok_or(BAD)?,
            right: x.checked_add(8).ok_or(BAD)?,
            top: y.checked_sub(8).ok_or(BAD)?,
            bottom: y.checked_add(8).ok_or(BAD)?,
        };
        if bounds.left < run.bounds.left
            || bounds.right > run.bounds.right
            || bounds.top < run.bounds.top
            || bounds.bottom > run.bounds.bottom
        {
            return Err(BAD);
        }
        Ok(Self {
            bounds,
            state: PresentationState::Ready,
            instance: Arc::new(()),
        })
    }

    fn observe(&mut self, x: i32, y: i32) {
        let (x, y) = (i64::from(x), i64::from(y));
        if self.state != PresentationState::Ready
            || x - 4 >= i64::from(self.bounds.right)
            || x + 4 <= i64::from(self.bounds.left)
            || y - 11 >= i64::from(self.bounds.bottom)
            || y - 2 <= i64::from(self.bounds.top)
        {
            return;
        }
        self.state = PresentationState::AwaitingDisplay;
    }
}

impl RoomRun {
    /// Enables the author-owned cue after the standalone room handoff.
    /// It does not award a collectible or update any preview progress.
    pub fn enable_old_site_heart_cue(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        self.old_site_heart_cue = Some(ContactProbe::attach(map, self)?);
        Ok(())
    }

    pub fn old_site_heart_cue_pending(&self) -> bool {
        self.old_site_heart_cue
            .as_ref()
            .is_some_and(|probe| probe.state == PresentationState::AwaitingDisplay)
    }

    /// Optional cue closes only after the actual attack has ended and the
    /// ordinary actor has stopped on real standing support.
    pub fn old_site_heart_cue_supported(&self) -> bool {
        if self.grip.crouched
            || self.actor.vertical.speed != 0.0
            || self.ordinary_dash.is_none_or(|dash| dash.active.is_some())
        {
            return false;
        }
        let x = self.actor.horizontal.position() - self.bounds.left;
        let y = self.actor.vertical.axis.position() - self.bounds.top;
        let terrain = &self.collision.terrain;
        if terrain.overlaps(x - 4, y - 11, x + 4, y)
            || !(x - 4..x + 4).all(|col| terrain.overlaps(col, y, col + 1, y + 1))
        {
            return false;
        }
        self.actor
            .vertical
            .is_grounded(|y| {
                self.collision.blocks_posture(
                    super::CollisionProbe::Ground,
                    x,
                    y - self.bounds.top,
                    false,
                )
            })
            .unwrap_or(false)
    }

    pub fn retire_old_site_heart_cue(&mut self) {
        self.old_site_heart_cue = None;
    }

    /// Called only after SDL returns from presenting the opening cue.
    pub fn opened_old_site_heart_cue(&mut self) -> Option<OldSiteCueTicket> {
        let probe = self.old_site_heart_cue.as_mut()?;
        if probe.state != PresentationState::AwaitingDisplay {
            return None;
        }
        probe.state = PresentationState::Displayed;
        Some(OldSiteCueTicket(Arc::clone(&probe.instance)))
    }

    /// Closes one displayed preview cue, without modifying inventory or progress.
    pub fn finished_old_site_heart_cue(&mut self, ticket: &OldSiteCueTicket) -> bool {
        if !self.old_site_heart_cue_supported() {
            return false;
        }
        let Some(probe) = self.old_site_heart_cue.as_mut() else {
            return false;
        };
        if probe.state != PresentationState::Displayed || !Arc::ptr_eq(&probe.instance, &ticket.0) {
            return false;
        }
        probe.state = PresentationState::Finished;
        true
    }

    pub(super) fn observe_old_site_heart_motion(&mut self, before: [i32; 2]) {
        if self.grip.crouched || self.lifecycle_enabled {
            return;
        }
        let after = [
            self.actor.horizontal.position(),
            self.actor.vertical.axis.position(),
        ];
        if before != after {
            if let Some(probe) = self.old_site_heart_cue.as_mut() {
                probe.observe(after[0], after[1]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        locomotion::NormalLocomotion,
        movement::{Direction, PixelAxis},
        room_run::{DashButtons, DashInput, GripInput, RoomInput},
        vertical::NormalVertical,
    };
    use std::borrow::Cow;

    fn fixture(name: &'static str, fake: bool, floor: &'static str) -> Map<'static> {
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
        let gem = node(
            "blackGem",
            vec![
                ("id", Value::Int(693)),
                ("x", Value::Int(56)),
                ("y", Value::Int(72)),
                ("fake", Value::Bool(fake)),
            ],
            vec![],
        );
        let solids = node(
            "solids",
            vec![(
                "innerText",
                Value::Text(Cow::Owned(format!(
                    "{}{}",
                    "0000000000000000\n".repeat(10),
                    floor.repeat(2)
                ))),
            )],
            vec![],
        );
        let room = node(
            "level",
            vec![
                ("name", Value::Text(Cow::Borrowed("lvl_s2"))),
                ("x", Value::Int(0)),
                ("y", Value::Int(0)),
                ("width", Value::Int(128)),
                ("height", Value::Int(96)),
            ],
            vec![solids, node("entities", vec![], vec![gem])],
        );
        Map {
            name,
            root: node("Map", vec![], vec![node("levels", vec![], vec![room])]),
        }
    }

    fn room(map: &Map<'_>, x: i32) -> RoomRun {
        let actor = NormalLocomotion {
            horizontal: PixelAxis::new(x),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(80), 0.0),
        };
        let mut room = RoomRun::load(map, "lvl_s2", actor).unwrap();
        room.enable_ordinary_dash();
        room
    }

    fn step(room: &mut RoomRun, map: &Map<'_>, pressed: bool, direction: Direction) {
        room.step_with_dash_buttons_lifecycle(
            map,
            RoomInput {
                direction,
                jump_held: false,
            },
            GripInput::default(),
            DashButtons {
                ordinary: DashInput {
                    pressed,
                    held: pressed,
                },
                crouch: DashInput::default(),
            },
        )
        .unwrap();
    }

    fn open(room: &mut RoomRun, map: &Map<'_>) -> OldSiteCueTicket {
        assert!(room.opened_old_site_heart_cue().is_none());
        for f in 0..15 {
            step(room, map, f == 0, Direction::Right);
            if let Some(ticket) = room.opened_old_site_heart_cue() {
                return ticket;
            }
        }
        panic!("no ordinary outbound attack contact");
    }

    #[test]
    fn only_a_supported_finished_attack_can_close_its_own_cue_once() {
        let map = fixture("2-OldSite", false, "1111111111111111\n");
        let mut a = room(&map, 28);
        let mut b = room(&map, 28);
        for r in [&mut a, &mut b] {
            r.enable_old_site_heart_cue(&map).unwrap();
            assert!(r.enable_old_site_heart_cue(&map).is_err());
        }
        let a_ticket = open(&mut a, &map);
        let b_ticket = open(&mut b, &map);
        assert!(!a.old_site_heart_cue_supported());
        assert!(!a.finished_old_site_heart_cue(&a_ticket));
        for r in [&mut a, &mut b] {
            for _ in 0..25 {
                step(r, &map, false, Direction::Neutral);
            }
            assert!(r.old_site_heart_cue_supported());
        }
        assert!(!a.finished_old_site_heart_cue(&b_ticket));
        assert!(!b.finished_old_site_heart_cue(&a_ticket));
        assert!(a.finished_old_site_heart_cue(&a_ticket));
        assert!(!a.finished_old_site_heart_cue(&a_ticket));
        b.retire_old_site_heart_cue();
        assert!(!b.finished_old_site_heart_cue(&b_ticket));
    }

    #[test]
    fn no_attack_and_wrong_identity_do_not_open_the_cue() {
        for (area, fake) in [("fixture-other", false), ("2-OldSite", true)] {
            let map = fixture(area, fake, "1111111111111111\n");
            let mut r = room(&map, 28);
            assert!(r.enable_old_site_heart_cue(&map).is_err());
            assert!(r.opened_old_site_heart_cue().is_none());
        }
        let map = fixture("2-OldSite", false, "1111111111111111\n");
        let mut r = room(&map, 28);
        r.enable_old_site_heart_cue(&map).unwrap();
        let mut crossed = false;
        for _ in 0..28 {
            step(&mut r, &map, false, Direction::Right);
            crossed |= (52..=61).contains(&r.actor.horizontal.position());
            assert!(r.opened_old_site_heart_cue().is_none());
        }
        assert!(crossed);
    }

    #[test]
    fn standing_close_requires_every_occupied_floor_column() {
        let map = fixture("2-OldSite", false, "0010000000000000\n");
        let gap = room(&map, 23);
        assert!(!gap.old_site_heart_cue_supported());
        let supported = room(&map, 20);
        assert!(supported.old_site_heart_cue_supported());
    }
}
