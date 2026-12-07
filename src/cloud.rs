//! Collision clock for the rideable bouncy clouds in Golden Ridge.

use crate::movement::PixelAxis;

#[derive(Clone, Copy, Debug)]
enum Phase {
    Waiting,
    Spring,
    Returning,
    Hidden(f32),
}

pub(crate) struct Cloud {
    pub slot: usize,
    axis: PixelAxis,
    start: i32,
    speed: f32,
    phase: Phase,
    fragile: bool,
}

pub(crate) struct CloudFrame {
    pub top: i32,
    pub solid: bool,
    pub launch: bool,
}

impl Cloud {
    pub fn new(slot: usize, top: i32, fragile: bool) -> Self {
        Self {
            slot,
            axis: PixelAxis::new(top),
            start: top,
            speed: 0.0,
            phase: Phase::Waiting,
            fragile,
        }
    }

    pub fn step(&mut self, riding: bool, dt: f32) -> Option<CloudFrame> {
        let mut launch = false;
        if matches!(self.phase, Phase::Waiting) && riding {
            self.speed = 180.0;
            self.phase = Phase::Spring;
        }
        let by = match self.phase {
            Phase::Waiting => 0.0,
            Phase::Spring => {
                if self.axis.position() >= self.start {
                    self.speed -= 1200.0 * dt;
                } else {
                    self.speed += 1200.0 * dt;
                    if self.speed >= -100.0 {
                        launch = riding;
                        self.phase = if self.fragile {
                            Phase::Hidden(2.5)
                        } else {
                            Phase::Returning
                        };
                    }
                }
                self.speed.max(-220.0) * dt
            }
            Phase::Returning => {
                let limit = 600.0 * dt;
                self.speed += (180.0 - self.speed).clamp(-limit, limit);
                let remaining =
                    self.start.checked_sub(self.axis.position())? as f32 - self.axis.remainder();
                let move_y = self.speed * dt;
                if move_y >= remaining {
                    self.phase = Phase::Waiting;
                    self.speed = 0.0;
                    remaining
                } else {
                    move_y
                }
            }
            Phase::Hidden(remaining) => {
                if remaining > dt {
                    self.phase = Phase::Hidden(remaining - dt);
                } else {
                    self.axis = PixelAxis::new(self.start);
                    self.speed = 0.0;
                    self.phase = Phase::Waiting;
                }
                0.0
            }
        };
        self.axis.advance(by)?;
        Some(CloudFrame {
            top: self.axis.position(),
            solid: !matches!(self.phase, Phase::Hidden(_)),
            launch,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const DT: f32 = crate::room_run::REFERENCE_DT;

    #[test]
    fn normal_cloud_dips_twelve_pixels_then_launches_the_rider() {
        let mut cloud = Cloud::new(0, 120, false);
        let rows: Vec<_> = (0..60).map(|t| cloud.step(t < 23, DT).unwrap()).collect();
        assert_eq!(rows.iter().map(|r| r.top).max(), Some(132));
        assert_eq!(rows.iter().position(|r| r.launch), Some(22));
        assert!(rows.iter().all(|r| r.solid));
        assert_eq!(rows.last().unwrap().top, 120);
    }

    #[test]
    fn fragile_cloud_stays_absent_then_reforms_at_its_authored_height() {
        let mut cloud = Cloud::new(0, 120, true);
        for _ in 0..22 {
            assert!(cloud.step(true, DT).unwrap().solid);
        }
        let launched = cloud.step(true, DT).unwrap();
        assert!(launched.launch && !launched.solid);
        for _ in 0..135 {
            assert!(!cloud.step(false, DT).unwrap().solid);
        }
        let mut last = cloud.step(false, DT).unwrap();
        for _ in 0..29 {
            last = cloud.step(false, DT).unwrap();
        }
        assert!(last.solid);
        assert_eq!(last.top, 120);
    }
}
