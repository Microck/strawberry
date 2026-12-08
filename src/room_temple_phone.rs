//! Mirror Temple's upper-landing phone interaction and scripted walk.

use super::{Recovery, RoomInput, RoomRun, RoomTick, REFERENCE_DT};
use crate::{
    locomotion::{CollisionProbe, LocomotionTick},
    map::{Node, Value},
    movement::Direction,
    room_collision::{coord, SolidRect},
    terrain::TerrainError,
};

const WALK_MAX: f32 = 64.0;
const WALK_ACCELERATION: f32 = 1000.0;
const PICKUP_TICKS: u8 = 31;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Ready,
    Opening,
    Walking,
    PickingUp(u8),
    OnPhone,
    Closing,
}

pub(super) struct TemplePhone {
    rect: SolidRect,
    x: i32,
    phase: Phase,
    side: i32,
}

impl TemplePhone {
    pub(super) fn load(room: &Node<'_>) -> Result<Option<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid Mirror Temple phone trigger");
        let mut triggers = room
            .children
            .iter()
            .filter(|node| node.name == "triggers")
            .flat_map(|node| &node.children)
            .filter(|node| {
                node.name == "interactTrigger"
                    && node.attributes.iter().any(|(key, value)| {
                        *key == "event"
                            && matches!(value, Value::Text(event) if event == "ch5_theo_phone")
                    })
            });
        let Some(node) = triggers.next() else {
            return Ok(None);
        };
        if triggers.next().is_some() {
            return Err(BAD);
        }
        let left = coord(node, "x").ok_or(BAD)?;
        let top = coord(node, "y").ok_or(BAD)?;
        let size = |name| coord(node, name).filter(|n| *n > 0).ok_or(BAD);
        let width = size("width")?;
        Ok(Some(Self {
            rect: SolidRect {
                left,
                top,
                right: left.checked_add(width).ok_or(BAD)?,
                bottom: top.checked_add(size("height")?).ok_or(BAD)?,
            },
            x: left.checked_add(width / 2).ok_or(BAD)?,
            phase: Phase::Ready,
            side: -1,
        }))
    }
}

impl RoomRun {
    /// Talk shares the dash control only while standing in this authored trigger.
    pub fn mirror_phone_ready(&self) -> bool {
        let Some(phone) = self.mirror_phone.as_ref() else {
            return false;
        };
        if self.mirror_phone_done
            || phone.phase != Phase::Ready
            || !matches!(self.recovery, Recovery::Active)
            || self.ended
            || self.horizontal_handoff.is_some()
            || self.up_handoff.is_some()
            || self.down_handoff.is_some()
            || self.grip.crouched
            || self.grip.current.is_some()
            || !self
                .ordinary_dash
                .is_some_and(|dash| dash.active.is_none() && dash.dream_flight.is_none())
        {
            return false;
        }
        let Some((x, y)) = self
            .actor
            .horizontal
            .position()
            .checked_sub(self.bounds.left)
            .zip(
                self.actor
                    .vertical
                    .axis
                    .position()
                    .checked_sub(self.bounds.top),
            )
        else {
            return false;
        };
        (phone.rect.left..phone.rect.right).contains(&x)
            && phone.rect.overlaps(
                x.saturating_sub(4),
                y.saturating_sub(self.collider_height()),
                x.saturating_add(4),
                y,
            )
            && self
                .actor
                .vertical
                .is_grounded(|y| {
                    self.collision.blocks_posture(
                        CollisionProbe::Ground,
                        x,
                        y.saturating_sub(self.bounds.top),
                        false,
                    )
                })
                .unwrap_or(false)
    }

    pub fn begin_mirror_phone(&mut self) -> bool {
        if !self.mirror_phone_ready() {
            return false;
        }
        let phone = self.mirror_phone.as_mut().unwrap();
        let x = self.actor.horizontal.position() - self.bounds.left;
        phone.side = if x < phone.x { 1 } else { -1 };
        phone.phase = Phase::Opening;
        self.grip.facing = phone.side;
        self.actor.horizontal_speed = 0.0;
        self.actor.vertical.speed = 0.0;
        self.jump_buffer = self.jump_buffer.map(|_| 0.0);
        if let Some(dash) = self.ordinary_dash.as_mut() {
            dash.button_buffer = 0.0;
        }
        true
    }

    pub fn mirror_phone_facing(&self) -> Option<Direction> {
        let phone = self.mirror_phone.as_ref()?;
        (phone.phase != Phase::Ready).then_some(if phone.side < 0 {
            Direction::Left
        } else {
            Direction::Right
        })
    }

    /// The phone pickup changes the drawn pose, not the collision posture.
    pub fn mirror_phone_ducking(&self) -> bool {
        self.mirror_phone
            .as_ref()
            .is_some_and(|phone| phone.phase == Phase::OnPhone)
    }

    pub fn mirror_phone_picking_up(&self) -> bool {
        self.mirror_phone
            .as_ref()
            .is_some_and(|phone| matches!(phone.phase, Phase::Walking | Phase::PickingUp(_)))
    }

    pub fn mirror_phone_cue(&mut self, id: u16) -> bool {
        let Some(phone) = self.mirror_phone.as_mut() else {
            return false;
        };
        phone.phase = match (id, phone.phase) {
            (0, Phase::Opening) => Phase::Walking,
            (1, Phase::OnPhone) => Phase::Closing,
            _ => return false,
        };
        true
    }

    pub fn mirror_phone_finish(&mut self) -> bool {
        let Some(phone) = self.mirror_phone.as_mut() else {
            return false;
        };
        if phone.phase != Phase::Closing {
            return false;
        }
        phone.phase = Phase::Ready;
        self.mirror_phone_done = true;
        true
    }

    pub(super) fn step_mirror_phone(&mut self, input: RoomInput) -> Option<RoomTick> {
        let phone = self.mirror_phone.as_mut()?;
        let mut blocked_x = false;
        match phone.phase {
            Phase::Walking => {
                let origin = self.bounds.left;
                let local_y = self
                    .actor
                    .vertical
                    .axis
                    .position()
                    .checked_sub(self.bounds.top)?;
                let movement = self.actor.horizontal.advance_until_blocked(
                    self.actor.horizontal_speed * REFERENCE_DT,
                    |x| {
                        x.checked_sub(origin).is_none_or(|x| {
                            self.collision.blocks_posture(
                                CollisionProbe::Horizontal,
                                x,
                                local_y,
                                false,
                            )
                        })
                    },
                )?;
                blocked_x = movement.blocked;
                let target = origin.checked_add(phone.x)?;
                let remaining = (i64::from(target) - i64::from(self.actor.horizontal.position()))
                    as f32
                    - self.actor.horizontal.remainder();
                if blocked_x || remaining * phone.side as f32 <= 1.0 {
                    self.actor.horizontal_speed = 0.0;
                    phone.phase = Phase::PickingUp(PICKUP_TICKS);
                } else {
                    let speed = &mut self.actor.horizontal_speed;
                    let delta = WALK_ACCELERATION * REFERENCE_DT;
                    *speed += (WALK_MAX * phone.side as f32 - *speed).clamp(-delta, delta);
                }
            }
            Phase::PickingUp(1) => phone.phase = Phase::OnPhone,
            Phase::PickingUp(remaining) => phone.phase = Phase::PickingUp(remaining - 1),
            _ => {}
        }
        // Remember the held jump throughout the lock, so it cannot become a
        // new press merely because the dialogue ended.
        self.previous_jump_held = input.jump_held;
        Some(RoomTick {
            motion: LocomotionTick {
                before_move_grounded: true,
                jumped: false,
                blocked_x,
                blocked_y: false,
            },
            left_bounds: false,
            side_exit: None,
        })
    }
}
