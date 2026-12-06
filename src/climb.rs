//! Kinematics for the ordinary, attached portion of stationary-wall climbing.
//! State selection, wall detection, hops, and climb jumps are separate.

use crate::movement::PixelAxis;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClimbMotion {
    Up,
    #[default]
    Hold,
    Down,
}

/// Pre-move observations from the caller's wall and floor probes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClimbContact {
    pub grounded: bool,
    pub upward_blocked: bool,
    pub slips_if_idle: bool,
    pub wall_below: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AttachedClimb {
    pub axis: PixelAxis,
    pub speed: f32,
    pub stamina: f32,
    lockout: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClimbTick {
    pub blocked: bool,
    pub exhausted: bool,
}

impl AttachedClimb {
    /// Start after the wall grab is accepted. Horizontal snap is not simulated.
    pub fn begin(axis: PixelAxis, incoming_speed: f32, stamina: f32) -> Option<Self> {
        (incoming_speed.is_finite() && stamina.is_finite()).then_some(Self {
            axis,
            speed: incoming_speed * 0.2,
            stamina,
            lockout: 0.1,
        })
    }

    pub fn lockout(self) -> f32 {
        self.lockout
    }

    /// Advance while attached and clear vertical momentum on terrain contact.
    /// The caller handles release, ledge hops, climb blockers, lift boosts,
    /// directional climb jumps, and transitions. A failed step changes nothing.
    pub fn step(
        &mut self,
        motion: ClimbMotion,
        contact: ClimbContact,
        dt: f32,
        terrain_at_y: impl FnMut(i32) -> bool,
    ) -> Option<ClimbTick> {
        if dt <= 0.0 || !dt.is_finite() || !self.speed.is_finite() || !self.stamina.is_finite() {
            return None;
        }
        let mut next = *self;
        next.lockout -= dt;
        if contact.grounded {
            next.stamina = 110.0;
        }
        let unlocked = next.lockout <= 0.0;
        let (target, effort, can_slip) = match (unlocked, motion) {
            (true, ClimbMotion::Up) if !contact.upward_blocked => (-45.0, ClimbMotion::Up, false),
            (true, ClimbMotion::Up) => {
                next.speed = next.speed.max(0.0);
                (0.0, ClimbMotion::Hold, true)
            }
            (true, ClimbMotion::Down) if !contact.grounded => (80.0, ClimbMotion::Down, false),
            (true, ClimbMotion::Down) => {
                next.speed = next.speed.min(0.0);
                (0.0, ClimbMotion::Hold, false)
            }
            _ => (0.0, ClimbMotion::Hold, true),
        };
        let target = if can_slip && contact.slips_if_idle {
            30.0
        } else {
            target
        };
        let amount = 900.0 * dt;
        next.speed = if next.speed < target {
            (next.speed + amount).min(target)
        } else {
            (next.speed - amount).max(target)
        };
        if next.speed > 0.0 && motion != ClimbMotion::Down && !contact.wall_below {
            next.speed = 0.0;
        }
        if unlocked {
            match effort {
                ClimbMotion::Up => next.stamina -= 45.454_544 * dt,
                ClimbMotion::Hold => next.stamina -= 10.0 * dt,
                ClimbMotion::Down => {}
            }
        }
        if !next.stamina.is_finite() {
            return None;
        }
        let moved = next
            .axis
            .advance_until_blocked(next.speed * dt, terrain_at_y)?;
        if moved.blocked {
            next.speed = 0.0;
        }
        *self = next;
        Some(ClimbTick {
            blocked: moved.blocked,
            exhausted: next.stamina <= 0.0,
        })
    }
}
