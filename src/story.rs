//! Runtime state for a room's first authored scripted encounter.

use crate::{
    locomotion::NormalLocomotion,
    map::{Node, Value},
    room_collision::coord,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Encounter {
    pub(crate) x: i32,
    pub(crate) y: i32,
    first_x: i32,
    last_x: i32,
    delay: Option<u8>,
}

impl Encounter {
    pub(crate) fn load(room: &Node<'_>, left: i32, top: i32) -> Option<Self> {
        let entity = room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|group| &group.children)
            .find(|e| {
                e.name == "npc"
                    && e.attributes.iter().any(|(key, value)| {
                        *key == "npc"
                            && matches!(value, Value::Text(kind) if kind == "granny_00_house")
                    })
            })?;
        let x = left.checked_add(coord(entity, "x")?)?;
        let y = top.checked_add(coord(entity, "y")?)?;
        Some(Self {
            x,
            y,
            first_x: left.checked_add(96)?,
            last_x: x.checked_add(16)?,
            delay: None,
        })
    }

    pub(crate) fn locked(self) -> bool {
        self.delay == Some(0)
    }

    /// The authored scene is queued after its room entity observes arrival.
    /// Two further player updates run before the first scripted update.
    pub(crate) fn sample(&mut self, x: i32, y: i32, facing: i32, standing_on_ground: bool) {
        if let Some(ticks) = self.delay.as_mut() {
            *ticks = ticks.saturating_sub(1);
        } else if standing_on_ground
            && (self.first_x..=self.last_x).contains(&x)
            && i64::from(y).abs_diff(i64::from(self.y)) < 4
            && i64::from(facing) == (i64::from(self.x) - i64::from(x)).signum()
        {
            self.delay = Some(2);
        }
    }
}

fn approach(now: f32, target: f32, amount: f32) -> f32 {
    if now < target {
        (now + amount).min(target)
    } else {
        (now - amount).max(target)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WalkTarget {
    Near(i32),
    Exact(i32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ScriptedWalk {
    target: WalkTarget,
    initial_side: i64,
}

impl ScriptedWalk {
    pub(crate) fn new(target: WalkTarget, from: i32) -> Self {
        let (WalkTarget::Near(to) | WalkTarget::Exact(to)) = target;
        Self {
            target,
            initial_side: (i64::from(to) - i64::from(from)).signum(),
        }
    }

    /// Drive scripted X speed for this update. If false, idle scene friction applies.
    /// Exact walks stop at the target, preserving the actor's fractional carry.
    pub(crate) fn drive(
        self,
        actor: &mut NormalLocomotion,
        dt: f32,
        mut solid: impl FnMut(i32) -> bool,
    ) -> bool {
        let (WalkTarget::Near(to) | WalkTarget::Exact(to)) = self.target;
        let x = actor.horizontal.position();
        let delta = i64::from(to) - i64::from(x);
        let side = delta.signum();
        if let WalkTarget::Exact(_) = self.target {
            if side != self.initial_side || side == 0 {
                actor.horizontal =
                    crate::movement::PixelAxis::from_snapshot(to, actor.horizontal.remainder())
                        .unwrap_or(actor.horizontal);
                actor.horizontal_speed = 0.0;
                return false;
            }
        } else if delta.unsigned_abs() <= 4 {
            return false;
        }
        let Some(next) = x.checked_add(side as i32) else {
            return false;
        };
        if solid(next) {
            return false;
        }
        actor.horizontal_speed = approach(actor.horizontal_speed, 64.0 * side as f32, 1000.0 * dt);
        true
    }
}

pub(crate) fn settle(actor: &mut NormalLocomotion, grounded: bool, moving: bool, dt: f32) {
    if !grounded {
        actor.vertical.speed = approach(actor.vertical.speed, 160.0, 900.0 * dt);
    }
    if moving {
        return;
    }
    let vx = actor.horizontal_speed;
    let vx = if vx.abs() > 90.0 {
        approach(vx, 90.0 * vx.signum(), 2500.0 * dt)
    } else {
        vx
    };
    actor.horizontal_speed = approach(vx, 0.0, 1000.0 * dt);
}
