//! Fixed-step rooftop pursuit preview. Camera easing and attack time dilation
//! are deliberately separate from this clock.

use crate::room_run::REFERENCE_DT;

pub(crate) const VIEW_WIDTH: i32 = 320;
const CAMERA_LOOK_AHEAD: i32 = 48;
const FOLLOW_TICKS: u16 = 105;
const CHARGE_TICKS: u16 = 25;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    Following(u16),
    Charging(u16),
    Attacking(f32),
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct RooftopPursuit {
    pos: [f32; 2],
    offset: f32,
    follow_speed: f32,
    phase: Phase,
    visible: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Contact {
    None,
    Bounce,
    Hit,
}

pub(crate) fn camera_left(player_x: i32, left: i32, right: i32) -> i32 {
    player_x
        .saturating_sub(VIEW_WIDTH / 2 - CAMERA_LOOK_AHEAD)
        .clamp(left, right.saturating_sub(VIEW_WIDTH).max(left))
}

fn toward(current: f32, target: f32, amount: f32) -> f32 {
    if current < target {
        (current + amount).min(target)
    } else {
        (current - amount).max(target)
    }
}

impl RooftopPursuit {
    pub(crate) fn new(pos: [i32; 2], camera: i32) -> Self {
        Self {
            pos: pos.map(|n| n as f32),
            offset: (i64::from(pos[0]) - i64::from(camera)) as f32,
            follow_speed: 0.0,
            phase: Phase::Following(0),
            visible: true,
        }
    }

    pub(crate) fn freeze_world_next(self) -> bool {
        matches!(self.phase, Phase::Charging(ticks) if ticks < 3)
    }

    pub(crate) fn advance_hitstop(&mut self) {
        if let Phase::Charging(ticks @ 0..=2) = self.phase {
            self.phase = Phase::Charging(ticks + 1);
        }
    }

    pub(crate) fn enter_camera(&mut self, camera: i32) {
        // The viewport snaps at a room boundary; the hazard stays where it was.
        self.offset = self.pos[0] - camera as f32;
    }

    pub(crate) fn retreat(&mut self, camera: i32) {
        self.offset = -48.0;
        self.pos[0] = camera as f32 + self.offset;
        self.follow_speed = 0.0;
        self.phase = Phase::Following(0);
        self.visible = false;
    }

    pub(crate) fn position(self) -> Option<([f32; 2], bool)> {
        self.visible
            .then_some((self.pos, matches!(self.phase, Phase::Charging(_))))
    }

    pub(crate) fn step(&mut self, camera: i32, target_center_y: f32) {
        let camera = camera as f32;
        let dt = REFERENCE_DT;
        self.phase = match self.phase {
            Phase::Following(ticks) => {
                self.offset = toward(self.offset, 20.0, 80.0 * dt);
                self.pos[0] = camera + self.offset;
                self.pos[1] =
                    toward(self.pos[1] + 4.0, target_center_y, self.follow_speed * dt) - 4.0;
                self.follow_speed = toward(self.follow_speed, 100.0, 300.0 * dt);
                self.visible |= self.offset >= 0.0;
                if ticks + 1 == FOLLOW_TICKS {
                    Phase::Charging(0)
                } else {
                    Phase::Following(ticks + 1)
                }
            }
            Phase::Charging(ticks) => {
                // Three preview freeze updates precede the charge motion.
                if ticks >= 3 {
                    self.offset = toward(self.offset, 0.0, 40.0 * dt);
                    self.pos[0] = camera + self.offset;
                    self.pos[1] = toward(self.pos[1] + 4.0, target_center_y, 30.0 * dt) - 4.0;
                }
                if ticks + 1 == CHARGE_TICKS {
                    Phase::Attacking(0.0)
                } else {
                    Phase::Charging(ticks + 1)
                }
            }
            Phase::Attacking(speed) => {
                self.pos[0] += speed * dt;
                if self.pos[0] >= camera + VIEW_WIDTH as f32 + 48.0 {
                    self.offset = -48.0;
                    self.pos[0] = camera + self.offset;
                    self.visible = false;
                    Phase::Following(0)
                } else {
                    Phase::Attacking(toward(speed, 500.0, 2000.0 * dt))
                }
            }
        };
    }

    pub(crate) fn contact(self, x: f32, feet: f32, previous_feet: f32, height: i32) -> Contact {
        if !self.visible {
            return Contact::None;
        }
        let [bx, by] = self.pos;
        let bounce_top = by - 11.0;
        let hurt_bottom = feet - 2.0;
        if previous_feet - 2.0 <= bounce_top
            && hurt_bottom >= bounce_top
            && x + 4.0 > bx - 11.0
            && x - 4.0 < bx + 17.0
        {
            return Contact::Bounce;
        }
        let dx = bx + 3.0 - (bx + 3.0).clamp(x - 4.0, x + 4.0);
        let dy = by + 4.0 - (by + 4.0).clamp(feet - height as f32, hurt_bottom);
        if dx * dx + dy * dy < 14.0 * 14.0 {
            Contact::Hit
        } else {
            Contact::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opening_motion_uses_the_previous_vertical_approach_speed() {
        let mut boss = RooftopPursuit::new([1872, -724], 1834);
        for (i, py) in [-709.5, -709.5, -711.5, -712.5].into_iter().enumerate() {
            boss.step(1834, py);
            let ([x, y], _) = boss.position().unwrap();
            assert!((x - (1872.0 - (i + 1) as f32 * 80.0 / 60.0)).abs() < 0.001);
            assert!((y - (-724.0 + ((i * (i + 1)) as f32) / 24.0)).abs() < 0.001);
        }
    }

    #[test]
    fn changing_rooms_does_not_teleport_the_pursuer() {
        let mut boss = RooftopPursuit::new([300, 45], 270);
        boss.enter_camera(350);
        assert_eq!(boss.position(), Some(([300.0, 45.0], false)));
        boss.step(350, 49.0);
        let x = boss.position().unwrap().0[0];
        assert!((x - (300.0 + 80.0 / 60.0)).abs() < 0.001);
    }

    #[test]
    fn charge_then_attack_reforms_offscreen_and_collision_has_two_outcomes() {
        let mut boss = RooftopPursuit::new([25, 45], 0);
        assert_eq!(boss.contact(25.0, 37.0, 35.0, 11), Contact::Bounce);
        assert_eq!(boss.contact(25.0, 45.0, 44.0, 11), Contact::Hit);
        assert_eq!(boss.contact(250.0, 45.0, 44.0, 11), Contact::None);
        for _ in 0..FOLLOW_TICKS {
            boss.step(0, 49.0);
        }
        assert!(boss.position().unwrap().1);
        let before = boss.position();
        for _ in 0..3 {
            assert!(boss.freeze_world_next());
            boss.advance_hitstop();
            assert_eq!(boss.position(), before);
        }
        assert!(!boss.freeze_world_next());
        for _ in 3..CHARGE_TICKS {
            boss.step(0, 49.0);
        }
        assert!(matches!(boss.phase, Phase::Attacking(_)));
        for _ in 0..60 {
            boss.step(0, 49.0);
            if boss.position().is_none() {
                assert_eq!(boss.contact(0.0, 50.0, 49.0, 11), Contact::None);
                return;
            }
        }
        panic!("pursuer did not retreat beyond the camera");
    }
}
