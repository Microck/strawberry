//! Fixed-step ordinary dash motion. Inventory and state entry belong to the caller.

use crate::{
    locomotion::{CollisionProbe, NormalLocomotion},
    movement::Direction,
    room_run::REFERENCE_DT,
};

/// Digital aim sampled when the burst launches, not when the button was pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerticalAim {
    Up,
    Neutral,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DashAim {
    pub horizontal: Direction,
    pub vertical: VerticalAim,
}

impl DashAim {
    fn unit(self, facing: Direction) -> [f32; 2] {
        let horizontal =
            if self.horizontal == Direction::Neutral && self.vertical == VerticalAim::Neutral {
                if facing == Direction::Left {
                    Direction::Left
                } else {
                    Direction::Right
                }
            } else {
                self.horizontal
            };
        let x = match horizontal {
            Direction::Left => -1.0,
            Direction::Neutral => 0.0,
            Direction::Right => 1.0,
        };
        let y = match self.vertical {
            VerticalAim::Up => -1.0,
            VerticalAim::Neutral => 0.0,
            VerticalAim::Down => 1.0,
        };
        let scale = if x != 0.0 && y != 0.0 {
            std::f32::consts::FRAC_1_SQRT_2
        } else {
            1.0
        };
        [x * scale, y * scale]
    }
}

/// Phase represented by the just-completed step, including the entry tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DashTick {
    Freeze(u8),
    Windup,
    Burst,
    Exit,
    Contact { horizontal: bool, vertical: bool },
}

/// Straight flight in a stationary room. Room callers may recognize scoped
/// contacts which preserve the remaining dash rather than ending it.
#[derive(Clone, Copy, Debug)]
pub struct OrdinaryDash {
    age: u8,
    facing: Direction,
    aim: [f32; 2],
    grounded_duck: bool,
    ground_slide: bool,
    ceiling_clipped: bool,
    launch_jump_held: bool,
}

impl OrdinaryDash {
    /// Enter on the accepted button edge; the next three ticks do not move.
    pub fn start(actor: &mut NormalLocomotion, facing: Direction) -> Self {
        actor.horizontal_speed = 0.0;
        actor.vertical.start_grip(0.0);
        Self {
            age: 0,
            facing,
            aim: [0.0; 2],
            grounded_duck: false,
            ground_slide: false,
            ceiling_clipped: false,
            launch_jump_held: false,
        }
    }

    pub(crate) fn start_grounded_duck(actor: &mut NormalLocomotion, facing: Direction) -> Self {
        Self {
            grounded_duck: true,
            ..Self::start(actor, facing)
        }
    }

    pub(crate) fn uses_grounded_duck(self) -> bool {
        self.grounded_duck
    }

    pub(crate) fn freezes_world_next(&self) -> bool {
        self.age < 3
    }

    pub(crate) fn launches_next(self) -> bool {
        self.age == 3
    }

    pub(crate) fn next_is_burst(&self) -> bool {
        (3..=12).contains(&self.age)
    }

    pub(crate) fn can_enter_dream_on_contact(&self) -> bool {
        (3..=13).contains(&self.age)
    }

    pub(crate) fn resolved_aim(&self) -> [f32; 2] {
        self.aim
    }

    pub(crate) fn aims_straight_down(&self) -> bool {
        self.aim == [0.0, 1.0]
    }

    pub(crate) fn horizontal_side(&self) -> Option<i32> {
        match self.aim {
            [1.0, 0.0] => Some(1),
            [-1.0, 0.0] => Some(-1),
            _ => None,
        }
    }

    /// Advance by one raw fixed tick. Failure leaves the dash and actor intact.
    /// After Exit or Contact, the caller resumes its normal actor dispatch.
    pub fn step(
        &mut self,
        actor: &mut NormalLocomotion,
        aim: DashAim,
        blocked: impl FnMut(CollisionProbe, i32, i32) -> bool,
    ) -> Option<DashTick> {
        self.advance(actor, aim, blocked, true)
    }

    /// The room preview can keep a horizontally obstructed burst alive when
    /// it knows the contact came from static tiles rather than an entity.
    pub(crate) fn step_with_room_contact(
        &mut self,
        actor: &mut NormalLocomotion,
        aim: DashAim,
        blocked: impl FnMut(CollisionProbe, i32, i32) -> bool,
    ) -> Option<DashTick> {
        self.advance(actor, aim, blocked, false)
    }

    pub(crate) fn grounded_jump_side(
        &mut self,
        shelf: bool,
        held: bool,
        pressed: bool,
        direction: Direction,
        facing: i32,
    ) -> Option<i32> {
        if shelf && self.freezes_world_next() {
            self.launch_jump_held = held && (pressed || self.launch_jump_held);
        }
        // On this shelf, a held windup edge is accepted when the burst
        // samples its live direction, but not after travel has begun.
        if shelf && self.launches_next() && held && (pressed || self.launch_jump_held) {
            return Some(match direction {
                Direction::Left => -1,
                Direction::Right => 1,
                Direction::Neutral => facing,
            });
        }
        if pressed {
            self.horizontal_side()
        } else {
            None
        }
    }

    pub(crate) fn has_remaining_ticks(&self) -> bool {
        self.age < 14
    }

    /// Preserve an up-right burst after the caller confirms the measured roof tile.
    pub(crate) fn keep_roof_contact(&mut self, phase: DashTick) -> bool {
        if self.aim[0] <= 0.0
            || self.aim[1] >= 0.0
            || !matches!(
                phase,
                DashTick::Contact {
                    horizontal: false,
                    vertical: true
                }
            )
            || !(self.has_remaining_ticks() || self.ceiling_clipped)
        {
            return false;
        }
        self.ceiling_clipped = true;
        true
    }

    fn advance(
        &mut self,
        actor: &mut NormalLocomotion,
        aim: DashAim,
        blocked: impl FnMut(CollisionProbe, i32, i32) -> bool,
        end_on_contact: bool,
    ) -> Option<DashTick> {
        let mut next = *self;
        let mut candidate = *actor;
        next.age += 1;
        let tick = match next.age {
            1..=2 => DashTick::Freeze(3 - next.age),
            3 => DashTick::Windup,
            4..=14 => {
                if next.age == 4 {
                    next.aim = aim.unit(next.facing);
                    if next.grounded_duck && next.aim[0] != 0.0 && next.aim[1] > 0.0 {
                        next.aim = [next.aim[0].signum(), 0.0];
                        next.ground_slide = true;
                    }
                }
                let exit = next.age == 14;
                let [x, y] = next.aim;
                let speed = if exit {
                    160.0
                } else if next.ground_slide {
                    (240.0 * std::f32::consts::FRAC_1_SQRT_2) * 1.2
                } else {
                    240.0
                };
                candidate.horizontal_speed = x * speed;
                candidate.vertical.speed = if exit && y < 0.0 {
                    y * speed * 0.75
                } else if next.ceiling_clipped {
                    0.0
                } else {
                    y * speed
                };
                // The normal dash exit restores the upward component and can
                // clear a four-pixel corner in the direction of travel.
                let (horizontal, vertical) = candidate.integrate_with_upward_corner(
                    REFERENCE_DT,
                    exit && next.ceiling_clipped,
                    blocked,
                )?;
                if horizontal || vertical {
                    if end_on_contact {
                        next.age = 14;
                    }
                    DashTick::Contact {
                        horizontal,
                        vertical,
                    }
                } else if exit {
                    DashTick::Exit
                } else {
                    DashTick::Burst
                }
            }
            _ => return None,
        };
        *self = next;
        *actor = candidate;
        Some(tick)
    }
}
